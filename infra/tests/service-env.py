#!/usr/bin/env python3
"""Checks the variables infra/modules/railway gives each Railway service against the code of its image.

Usage: service-env.py <variable_names.json> [<repository root>]
  <variable_names.json>: the `variable_names` output of an env root, {"web": [...], "gateway": [...]}
  (names only; dry-run.sh step 16 reads it from a plan).

Both directions, for each service:
  1. every variable the image REQUIRES is set by the service (or by the image itself);
  2. every variable the service sets is READ by the image (or by the platform, see PLATFORM).

The required and read lists come from the code, not from a second hand-kept list:
  gateway  Rust sources of every crate compiled into the gitfacet-saas binary (the path
           dependencies of server/crates/saas, optional features left out, tests left out):
           required = "invalid configuration: <NAME> is required" (or "<A> or <B> is required",
           one of the two); read = every "<NAME>" string literal. The image's own ENV lines
           (dist/Dockerfile.saas) and dist/saas/entrypoint.sh count as set and read.
  web      TypeScript/JavaScript sources of web/ (app, lib, db, proxy.ts, next.config.ts, tests
           left out): required = requireEnv("<NAME>") and `<NAME> is missing` errors; read =
           process.env.<NAME>, process.env["<NAME>"] and "<NAME>" string literals.
Limit: a required variable is seen only when that literal wording names it: the gateway's
"invalid configuration: <NAME> is required", the front's requireEnv("<NAME>") or "<NAME> is missing".
A requirement written another way (a helper that receives the name from a variable or a formatted
string, an unwrap or panic on a missing variable, another message) is missed; so is a variable read
only through a name built at run time. Keep that wording for new required variables.
Only what the code cannot show is listed here, each with a reason: SDK_REQUIRED (variables a
library requires) and PLATFORM (variables read by Railway, Next.js or a library, not by our code).
Exit 0 when consistent, 1 with every problem listed, 2 on bad input.
"""

import json
import pathlib
import re
import sys

# Variables a library requires at startup or on first request, which no line of our code names
# as required.
SDK_REQUIRED = {
    "web": {
        "BETTER_AUTH_SECRET": "better-auth: signs sessions and encrypts the issuer's signing keys",
        # "A or B": one of the two. Email goes through Resend's SMTP relay (SMTP_PASSWORD) or Better
        # Auth Infrastructure (BETTER_AUTH_API_KEY); with neither, nobody can verify an email.
        "BETTER_AUTH_API_KEY or SMTP_PASSWORD": "sign-in codes and invitations are sent through one of them",
        "BETTER_AUTH_URL": "better-auth: base URL of the OIDC issuer the gateway trusts",
    },
    "gateway": {},
}
# Variables read by something other than our code.
PLATFORM = {
    "web": {
        "PORT": "Next.js standalone server.js: listening port",
        "HOSTNAME": "Next.js standalone server.js: listening address (:: for Railway's private network)",
    },
    "gateway": {
        "RAILWAY_RUN_UID": "read by Railway: starts the container as root so entrypoint.sh can hand the volume to user git",
    },
}

NAME = r"[A-Z][A-Z0-9_]{2,}"


def strip_rust_tests(text):
    """Drops `#[cfg(test)] mod … { … }` blocks (brace-matched) and `#[cfg(test)] mod tests;`."""
    out, i = [], 0
    for m in re.finditer(r"#\[cfg\(test\)\]\s*mod\s+\w+\s*([{;])", text):
        if m.start() < i:
            continue
        out.append(text[i:m.start()])
        if m.group(1) == ";":
            i = m.end()
            continue
        depth, j = 1, m.end()
        while j < len(text) and depth:
            depth += {"{": 1, "}": -1}.get(text[j], 0)
            j += 1
        i = j
    out.append(text[i:])
    return "".join(out)


def saas_crates(server):
    """Directories of server/crates/saas and its non-optional path dependencies, transitively."""
    todo, seen = [server / "crates" / "saas"], []
    while todo:
        crate = todo.pop().resolve()
        if crate in seen:
            continue
        seen.append(crate)
        manifest = (crate / "Cargo.toml").read_text(encoding="utf-8")
        deps = re.search(r"^\[dependencies\]\n(.*?)(?=^\[|\Z)", manifest, re.S | re.M)
        for line in (deps.group(1) if deps else "").splitlines():
            path = re.search(r'path\s*=\s*"([^"]+)"', line)
            if path and not re.search(r"optional\s*=\s*true", line):
                todo.append(crate / path.group(1))
    return seen


def gateway_code(root):
    server = root / "server"
    crates = saas_crates(server)
    if len(crates) < 5:
        sys.exit(f"service-env: only {len(crates)} crates found for gitfacet-saas: is the walk broken?")
    sources = []
    for crate in crates:
        for f in sorted((crate / "src").rglob("*.rs")):
            # Other binaries of a library crate (crates/gateway/src/main.rs is the single-tenant
            # gateway) and test files are not part of gitfacet-saas.
            if f.name in ("tests.rs",) or (f.name == "main.rs" and crate.name != "saas") or "tests" in f.relative_to(crate).parts:
                continue
            sources.append(strip_rust_tests(f.read_text(encoding="utf-8")))
    code = "\n".join(sources)
    required = [tuple(g for g in m.groups() if g) for m in re.finditer(
        rf"invalid configuration: ({NAME})(?: or ({NAME}))? is required", code)]
    read = set(re.findall(rf'"({NAME})"', code))
    dockerfile = (root / "dist" / "Dockerfile.saas").read_text(encoding="utf-8")
    env_block = re.search(r"^ENV (.*?)(?:\n(?!\s)|\Z)", dockerfile, re.S | re.M)
    image_env = set(re.findall(rf"({NAME})=", env_block.group(1) if env_block else ""))
    entrypoint = (root / "dist" / "saas" / "entrypoint.sh").read_text(encoding="utf-8")
    read |= set(re.findall(rf"\$\{{?({NAME})", entrypoint)) | image_env
    return required, read, image_env


def web_code(root):
    web = root / "web"
    files = [web / "proxy.ts", web / "next.config.ts"]
    for d in ("app", "lib", "db"):
        files += [f for f in sorted((web / d).rglob("*")) if f.suffix in (".ts", ".tsx", ".mjs", ".js")]
    code = "\n".join(f.read_text(encoding="utf-8") for f in files
                     if f.is_file() and ".test." not in f.name and "node_modules" not in f.parts)
    required = [(n,) for n in sorted(set(re.findall(rf'requireEnv\(\s*"({NAME})"', code)) |
                                     set(re.findall(rf'["`]({NAME}) is missing', code)))]
    read = set(re.findall(rf"process\.env\.({NAME})", code)) | set(re.findall(rf"""process\.env\[\s*["']({NAME})["']""", code)) | \
        set(re.findall(rf"""["']({NAME})["']""", code))
    return required, read, set()


def main():
    if len(sys.argv) not in (2, 3):
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        return 2
    root = pathlib.Path(sys.argv[2] if len(sys.argv) == 3 else pathlib.Path(__file__).resolve().parents[2])
    try:
        given = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
        assert isinstance(given, dict) and set(given) == {"web", "gateway"}
        assert all(isinstance(v, list) and all(isinstance(n, str) for n in v) for v in given.values())
    except (OSError, ValueError, AssertionError):
        print(f"service-env: {sys.argv[1]} is not {{\"web\": [names], \"gateway\": [names]}}", file=sys.stderr)
        return 2
    problems = []
    for service, scan in (("gateway", gateway_code), ("web", web_code)):
        required, read, image_env = scan(root)
        if not required:
            problems.append(f"{service}: no required variable found in the code: is the scan broken?")
        names = set(given[service])
        have = names | image_env
        for group in required + [tuple(n.split(" or ")) for n in SDK_REQUIRED[service]]:
            # CI runner OAuth is an opt-in feature. Its dedicated App variables are required only
            # when the environment enables the GitHub mode. A disabled service must not invent or
            # reuse the storage App credentials.
            if service == "web" and all(n.startswith("GITHUB_CI_APP_") for n in group) and not names.intersection(
                {"GITHUB_CI_MODE", "GITHUB_CI_APP_ID", "GITHUB_CI_APP_PRIVATE_KEY"}
            ):
                continue
            if not have & set(group):
                problems.append(f"{service}: the image requires {' or '.join(group)}, which the {service} service does not set")
        for n in sorted(names - read - set(PLATFORM[service])):
            problems.append(f"{service}: the {service} service sets {n}, which nothing in its image reads")
    if problems:
        print("service-env: the Railway services do not match their images:", file=sys.stderr)
        for p in problems:
            print(f"  - {p}", file=sys.stderr)
        print("Fix infra/modules/railway (locals) or the env roots' gateway_variables/web_variables. If a library or\n"
              "Railway reads the variable, add it to PLATFORM (or SDK_REQUIRED) in infra/tests/service-env.py with a reason.",
              file=sys.stderr)
        return 1
    print(f"service-env: gateway {len(given['gateway'])} and web {len(given['web'])} variables match what their images read and require")
    return 0


if __name__ == "__main__":
    sys.exit(main())
