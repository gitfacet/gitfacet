#!/usr/bin/env python3
import importlib.util
import json
import pathlib
import subprocess
import tempfile
import unittest
from unittest import mock

ROOT = pathlib.Path(__file__).parent
spec = importlib.util.spec_from_file_location("bench", ROOT / "bench.py")
bench = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bench)
maintenance_spec = importlib.util.spec_from_file_location(
    "maintenance", ROOT.parent / "e2e" / "load" / "maintenance.py"
)
maintenance = importlib.util.module_from_spec(maintenance_spec)
maintenance_spec.loader.exec_module(maintenance)


class BenchParsingTests(unittest.TestCase):
    def test_maintenance_without_lines_is_zero(self):
        summary = bench.aggregate_maintenance("plain gateway startup\n")
        self.assertEqual(summary["runs"], 0)
        self.assertEqual(summary["deferred"], 0)
        self.assertEqual(summary["failures"], 0)
        self.assertEqual(summary["deferrals_by_reason"], {})

    def test_maintenance_ansi_and_fields(self):
        text = (
            "\x1b[32mfacet maintenance completed\x1b[0m reason=timer active_readers=0 "
            "packs_before=2 packs_after=1 loose_before=5 loose_after=0 duration_ms=42 exclusive_ms=8\n"
            "facet maintenance deferred reason=active_readers active_readers=3\n"
            "facet maintenance failed reason=io\n"
        )
        summary = bench.aggregate_maintenance(text)
        self.assertEqual(summary["runs"], 1)
        self.assertEqual(summary["deferred"], 1)
        self.assertEqual(summary["deferrals_by_reason"], {"active_readers": 1})
        self.assertEqual(summary["failures"], 1)
        self.assertEqual(summary["max_exclusive_ms"], 8)
        self.assertEqual(summary["max_duration_ms"], 42)

    def test_load_maintenance_parser_contract_line(self):
        text = (
            "2026-12-22T14:00:00Z INFO facet maintenance completed "
            "reason=timer active_readers=0 packs_before=4 packs_after=2 "
            "loose_before=9 loose_after=0 duration_ms=42 exclusive_ms=8 "
            "runs_total=3 deferred_readers_total=1 deferred_writer_total=2 "
            "failed_total=0 skipped_total=0\n"
        )
        summary = maintenance.aggregate_maintenance(text)
        self.assertEqual(summary["runs"], 1)
        self.assertEqual(summary["max_exclusive_ms"], 8)
        self.assertEqual(summary["max_duration_ms"], 42)
        self.assertEqual(summary["records"][0]["runs_total"], 3)
        self.assertEqual(summary["records"][0]["deferred_writer_total"], 2)

    def test_maintenance_legacy_warnings_are_failures_or_deferrals(self):
        summary = bench.aggregate_maintenance(
            "repack deferred while readers hold pack descriptors\n"
            "commit graph maintenance fell back\n"
        )
        self.assertEqual(summary["deferred"], 1)
        self.assertEqual(summary["failures"], 1)

    def test_k_statistics_include_p50_and_max(self):
        values = {"1": [{"total_ms": 100, "seconds": 0.1, "cold": True}, {"total_ms": 30, "seconds": 0.03}, {"total_ms": 20, "seconds": 0.02}, {"total_ms": 10, "seconds": 0.01}], "10": [], "100": [], "500": []}
        result = bench.summarize_k_timings(values)
        self.assertEqual(result["1"]["samples"], 3)
        self.assertEqual(result["1"]["client_p50_ms"], 20)
        self.assertEqual(result["1"]["server_total_max_ms"], 30)
        self.assertEqual(result["1"]["all_samples"], 4)
        self.assertEqual(result["500"]["samples"], 0)

    def test_publication_fields_are_parsed(self):
        records = bench.parse_publication_log(
            "push publication author_ms=1 policy_ms=2 fanout_ms=3 targets=500 updated=20 failed=0 published=false total_ms=9\n"
        )
        self.assertEqual(records[0]["targets"], 500)
        self.assertEqual(records[0]["updated"], 20)
        self.assertEqual(records[0]["failed"], 0)
        self.assertFalse(records[0]["published"])
        self.assertEqual(records[0]["total_ms"], 9)

    def test_interleaving_cancels_linear_drift_for_both_actions(self):
        for requested, rounds in [(1, 4), (3, 4), (4, 4), (5, 6), (8, 8)]:
            with self.subTest(requested=requested):
                schedule = list(bench.permission_schedule(requested))
                self.assertEqual(schedule[0], (0, 1))
                self.assertEqual(len(schedule), 1 + 4 * rounds)
                for sample in range(1, rounds + 1):
                    self.assertCountEqual([k for n, k in schedule if n == sample], [1, 10, 100, 500])
                pushes = []
                by_action = {"GRANT": {}, "REVOKE": {}}
                for sample, k in schedule:
                    for action, buckets in by_action.items():
                        ordinal = len(pushes)
                        policy = 2536 + 215 * ordinal
                        row = dict(returncode=0, ordinal=ordinal, setup_pair=sample == 0,
                                   cold=ordinal == 0, policy_ms=policy, author_ms=350, fanout_ms=1400,
                                   total_ms=policy + 1750, seconds=(policy + 1750) / 1000)
                        buckets.setdefault(str(k), []).append(row)
                        pushes.append(row)
                for offset, buckets in enumerate(by_action.values()):
                    expected_position = 1 + 4 * rounds + offset
                    stats = bench.summarize_k_timings(buckets)
                    for k, values in stats.items():
                        positions = [p["ordinal"] for p in buckets[k] if not p["setup_pair"]]
                        self.assertEqual(sum(positions) / rounds, expected_position)
                        self.assertEqual(values["samples"], rounds)
                        self.assertAlmostEqual(values["server_policy_p50_ms"],
                                               2536 + 215 * expected_position, delta=0.001)
                        self.assertEqual(values["server_author_max_ms"], 350)
                        self.assertEqual(values["server_fanout_p50_ms"], 1400)
                fit = bench.policy_drift(pushes)
                self.assertEqual(fit["samples"], len(pushes))
                self.assertAlmostEqual(fit["slope_ms_per_push"], 215, delta=0.001)
                self.assertAlmostEqual(fit["intercept_ms"], 2536, delta=0.001)
                self.assertAlmostEqual(fit["r_squared"], 1)

    def test_drift_preserves_ordinal_gaps_and_undefined_fit(self):
        rows = [dict(ordinal=0, policy_ms=1, returncode=0),
                dict(ordinal=1, policy_ms=700, returncode=1),
                dict(ordinal=2, returncode=0),
                dict(ordinal=3, policy_ms=7, returncode=0)]
        self.assertEqual(bench.policy_drift(rows)["slope_ms_per_push"], 2)
        self.assertIsNone(bench.policy_drift(rows[:3])["slope_ms_per_push"])
        rows[-1]["policy_ms"] = 1
        self.assertEqual(bench.policy_drift(rows)["slope_ms_per_push"], 0)
        self.assertIsNone(bench.policy_drift(rows)["r_squared"])

    def test_peak_author_matches_only_passes_overlapping_the_author_phase(self):
        log = (
            "2026-12-22T17:40:33Z INFO facet maintenance completed duration_ms=18000 exclusive_ms=13000\n"
            "\x1b[32m2026-12-22T17:40:43.042356Z\x1b[0m INFO facet maintenance completed "
            "duration_ms=17033 exclusive_ms=10618\n"
            "2026-12-22T17:40:43.043Z INFO facet maintenance deferred duration_ms=17034 exclusive_ms=0\n"
            "2026-12-22T17:40:46Z INFO facet maintenance completed duration_ms=500 exclusive_ms=200\n"
            "2026-12-22T17:40:47.214446Z INFO push publication author_ms=9832 total_ms=13980\n"
        )
        publication = bench.parse_publication_log(log)[0]
        pushes = [dict(ordinal=0, k=1, action="GRANT", author_ms=354),
                  dict(ordinal=1, k=1, action="REVOKE", author_ms=9832, publication=publication)]
        maintenance = bench.aggregate_maintenance(log)
        peak = bench.peak_author(pushes, maintenance)
        self.assertEqual(peak["ordinal"], 1)
        self.assertEqual(peak["author_ms"], 9832)
        self.assertEqual(len(peak["overlapping_maintenance"]), 1)
        overlap = peak["overlapping_maintenance"][0]
        self.assertEqual(overlap["exclusive_ms"], 10618)
        self.assertAlmostEqual(overlap["pass_overlap_ms"], 9807.91, places=3)
        self.assertEqual(bench.peak_author(pushes, bench.aggregate_maintenance(""))["overlapping_maintenance"], [])
        del publication["timestamp"]
        self.assertFalse(bench.peak_author(pushes, maintenance)["timestamp_available"])
        self.assertIsNone(bench.peak_author([], maintenance))

    def test_cold_rebuild_metrics_keep_three_labels(self):
        result = bench.cold_rebuild_metrics(1.2, 500, 8, 0.2, 0.3, 7.9, 8.4, 0.7)
        self.assertEqual(result["one_facet_wall_seconds"], 1.2)
        self.assertEqual(result["facet_count"], 500)
        self.assertEqual(result["workers"], 8)
        self.assertEqual(result["projection_wall_seconds"], 7.9)
        self.assertEqual(result["gateway_first_successful_read_seconds"], 0.7)

    def test_nested_gateway_store_lookup_requires_one_match(self):
        with mock.patch.object(bench, "docker_exec", return_value="/tmp/default/private/depot/main.git\n"):
            self.assertEqual(
                str(bench.resolve_gateway_store("/tmp/git-acl", "main.git", "gateway")),
                "/tmp/default/private/depot/main.git",
            )
        with mock.patch.object(bench, "docker_exec", return_value=""):
            with self.assertRaises(RuntimeError):
                bench.resolve_gateway_store("/tmp/git-acl", "main.git", "gateway")
        with mock.patch.object(bench, "docker_exec", return_value="/a/main.git\n/b/main.git\n"):
            with self.assertRaises(RuntimeError):
                bench.resolve_gateway_store("/tmp/git-acl", "main.git", "gateway")

    def test_incremental_visibility_uses_written_path(self):
        selected = [
            {"target_folder": "facet-000", "expected_visible_paths": []},
            {"target_folder": "facet-001", "expected_visible_paths": []},
        ]
        self.assertEqual(bench.visible_facets_for_path(selected, "shared-500"), 2)
        self.assertEqual(bench.visible_facets_for_path(selected, "hidden-only"), 0)
        self.assertEqual(bench.visible_facets_for_path(selected, "facet-000/marker.txt"), 1)

    def test_failed_phase_keeps_partial_report(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)
            (root / "manifest.json").write_text(json.dumps({
                "seed": 1, "facets": [], "total_commits": 1, "hidden_oids": [],
                "secret_markers": [], "grant_revoke_events": [],
            }))
            args = mock.Mock(
                out=str(root), mode="engine-cli", gateway_url=None, engine_bin=None,
                gateway_log=None, gateway_storage=None, gateway_container=None,
                report_out=str(root / "benchmark.json"), tmp_dir=None, profile="quick",
                probe_count=0, repeats=1, jobs=1,
            )
            with mock.patch.object(bench, "clone_and_measure", side_effect=RuntimeError("simulated")):
                with self.assertRaises(RuntimeError):
                    bench.run(args)
            report = json.loads((root / "benchmark.json").read_text())
            self.assertFalse(report["complete"])
            self.assertEqual(report["phase_status"], "failed")
            self.assertEqual(report["metrics"]["clone_reports"], [])

    def test_publication_counts_validate_permission_and_content_pushes(self):
        event = {"action": "GRANT"}
        with tempfile.TemporaryDirectory() as temp:
            log = pathlib.Path(temp) / "gateway.log"
            log.write_text("")
            def emit_content(*_args, **_kwargs):
                with log.open("a") as output:
                    output.write("2026-01-01T00:00:00Z INFO push publication author_ms=1 policy_ms=2 fanout_ms=3 targets=20 updated=2 failed=0 published=false total_ms=6\n")
                return {"returncode": 0, "seconds": 0.1}
            with mock.patch.object(bench, "push_event", side_effect=emit_content):
                content = bench.push_with_publication("remote", {"action": "CONTENT"}, pathlib.Path(temp), 1, "CONTENT", 1, False, str(log))
            self.assertTrue(content["transition_valid"])
            with mock.patch.object(bench, "push_event", side_effect=emit_content):
                permission = bench.push_with_publication("remote", event, pathlib.Path(temp), 1, "GRANT", 1, False, str(log))
            self.assertFalse(permission["transition_valid"])
            self.assertEqual(permission["updated"], 2)

            def emit_permission(*_args, **_kwargs):
                with log.open("a") as output:
                    output.write("2026-01-01T00:00:00Z INFO push publication targets=2 updated=2 failed=0 published=true\n")
                return {"returncode": 0, "seconds": 0.1}
            with mock.patch.object(bench, "push_event", side_effect=emit_permission):
                permission = bench.push_with_publication("remote", event, pathlib.Path(temp), 1, "GRANT", 2, False, str(log))
            self.assertTrue(permission["transition_valid"])

    def test_interrupted_gateway_keeps_clone_and_publication_evidence(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)
            report = root / "benchmark.json"
            (root / "manifest.json").write_text(json.dumps({
                "seed": 1, "facets": [], "total_commits": 2000, "hidden_oids": [],
                "grant_revoke_events": [{"action": "GRANT", "k": 1}],
            }))
            args = mock.Mock(
                out=str(root), mode="gateway-http", gateway_url="http://gateway/repo.git",
                gateway_log=None, gateway_storage=None, gateway_container=None,
                report_out=str(report), tmp_dir=None, profile="quick", probe_count=0,
                repeats=1, jobs=1, gateway_first_read_seconds=1.5, gateway_first_read_caller="admin",
            )
            def clone(_remote, work, name, _repeats):
                path = work / name
                path.mkdir()
                return path, [0.2, 0.4], ""

            first = {"returncode": 0, "cold": True, "publication": {"updated": 499}}
            def push(*args):
                if args[4] == "GRANT":
                    return first
                snapshot = json.loads(report.read_text())
                self.assertEqual(snapshot["phase_status"], "gateway_push")
                self.assertEqual(snapshot["metrics"]["grant_timings_by_k"]["1"], [first])
                raise RuntimeError("interrupted during revoke")

            with mock.patch.object(bench, "clone_and_measure", side_effect=clone), \
                    mock.patch.object(bench, "inspect_clone", return_value={"leaks": 0}), \
                    mock.patch.object(bench, "push_with_publication", side_effect=push), \
                    self.assertRaisesRegex(RuntimeError, "interrupted during revoke"):
                bench.run(args)
            snapshot = json.loads(report.read_text())
            self.assertFalse(snapshot["complete"])
            metrics = snapshot["metrics"]
            self.assertEqual(len(metrics["clone_reports"]), 6)
            self.assertEqual(metrics["publication_evidence"]["matched"], 1)
            self.assertEqual(metrics["cold_rebuild"]["gateway_first_successful_read_seconds"], 1.5)
            self.assertEqual(metrics["cold_rebuild"]["gateway_first_facet_read_after_warmup_seconds"], 0.4)

    def test_gateway_failure_without_store_path_is_reported_before_settle(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)
            (root / "repo.git").mkdir()
            (root / "manifest.json").write_text(json.dumps({
                "seed": 1, "facets": [], "total_commits": 1, "hidden_oids": [],
                "secret_markers": [], "grant_revoke_events": [],
            }))
            log = root / "gateway.log"
            log.write_text("gateway ready\n")
            args = mock.Mock(
                out=str(root), mode="gateway-http", gateway_url="http://gateway/repo.git", engine_bin=None,
                gateway_log=str(log), gateway_storage="/tmp/git-acl", gateway_container="gateway",
                report_out=str(root / "benchmark.json"), tmp_dir=None, profile="quick",
                probe_count=0, repeats=1, jobs=1, gateway_first_read_seconds=None,
                gateway_first_read_caller=None,
            )
            with mock.patch.object(bench, "clone_and_measure", return_value=(None, [], "clone failed")):
                with self.assertRaisesRegex(RuntimeError, "store paths were not resolved"):
                    bench.run(args)
            report = json.loads((root / "benchmark.json").read_text())
            self.assertEqual(report["metrics"]["clone_reports"][0]["error"], "clone failed")

    def test_local_store_paths_settle_without_container(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)
            stores = []
            for name in ("main.git", "facets.git"):
                path = root / name
                code, _, error, _ = bench.git(["init", "--bare", str(path)])
                self.assertEqual(code, 0, error)
                stores.append(path)
            log = root / "gateway.log"
            log.write_text("gateway ready\n")
            result = bench.settle_gateway_maintenance(None, log, stores, wait_seconds=2)
            self.assertEqual(result["end_reason"], "below-threshold")

    def test_store_at_a_threshold_is_not_settled(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)
            store = root / "facets.git"
            code, _, error, _ = bench.git(["init", "--bare", str(store)])
            self.assertEqual(code, 0, error)
            blob = root / "blob"
            blob.write_text("one loose object\n")
            code, _, error, _ = bench.git(["--git-dir", str(store), "hash-object", "-w", str(blob)])
            self.assertEqual(code, 0, error)
            log = root / "gateway.log"
            log.write_text("gateway ready\n")
            for thresholds, reason in (((1, 1), "deadline"), ((1, 2), "below-threshold")):
                result = bench.settle_gateway_maintenance(
                    None, log, [store], wait_seconds=0.2, thresholds=thresholds
                )
                self.assertEqual(result["end_reason"], reason, thresholds)

    def test_engine_thresholds_come_from_the_engine_source(self):
        packs, loose = maintenance.engine_thresholds()
        self.assertGreater(packs, 0)
        self.assertGreater(loose, 0)
        with tempfile.TemporaryDirectory() as temp:
            source = pathlib.Path(temp) / "lib.rs"
            source.write_text("            maintenance_pack_threshold: 7,\n")
            with self.assertRaisesRegex(ValueError, "maintenance_loose_threshold"):
                maintenance.engine_thresholds(source)
            source.write_text(source.read_text() + "            maintenance_loose_threshold: 1_234,\n")
            self.assertEqual(maintenance.engine_thresholds(source), (7, 1234))

    def test_gateway_log_without_store_path_records_unavailable_settle(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)
            (root / "repo.git").mkdir()
            (root / "manifest.json").write_text(json.dumps({
                "seed": 1, "facets": [], "total_commits": 2000, "hidden_oids": [],
                "secret_markers": [], "grant_revoke_events": [],
            }))
            log = root / "gateway.log"
            log.write_text("gateway ready\n")
            args = mock.Mock(
                out=str(root), mode="gateway-http", gateway_url="http://gateway/repo.git", engine_bin=None,
                gateway_log=str(log), gateway_storage=None, gateway_container=None,
                report_out=str(root / "benchmark.json"), tmp_dir=None, profile="quick",
                probe_count=0, repeats=1, jobs=1, gateway_first_read_seconds=None,
                gateway_first_read_caller=None,
            )
            with mock.patch.object(bench, "live_gateway_matrix", return_value=([], 0, None)):
                report = bench.run(args)
            self.assertTrue(report["complete"])
            self.assertEqual(json.loads((root / "benchmark.json").read_text()), report)
            self.assertEqual(report["metrics"]["maintenance_settle"]["end_reason"], "store-paths-unavailable")


class FreeDiskTests(unittest.TestCase):
    def check(self, gib, path):
        script = pathlib.Path(__file__).with_name("require-free-disk.sh")
        return subprocess.run(["bash", str(script), str(gib), path], capture_output=True, text=True)

    def test_checks_the_volume_of_the_given_directory(self):
        with tempfile.TemporaryDirectory() as path:
            enough = self.check(0, path)
            self.assertEqual(enough.returncode, 0, enough.stderr)
            self.assertIn(path, enough.stdout)
            short = self.check(10**9, path)
            self.assertEqual(short.returncode, 1)
            self.assertIn("not enough free disk", short.stderr)


if __name__ == "__main__":
    unittest.main()
