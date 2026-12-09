//! Lignes de paquet Git (« pkt-line ») : lecture, écriture, réécriture de l'annonce des
//! références et lecture des `want` d'une demande d'objets.
//!
//! La passerelle parle toujours le protocole v0 avec josh : elle ne lui transmet pas
//! l'en-tête `Git-Protocol`, et josh `r26.08.28` répond de toute façon en v0. Un client v2
//! (le défaut de git) se replie alors sur v0. Toute réponse de josh qui ne serait pas une
//! annonce v0 est refusée (fermé), jamais relayée telle quelle.

use std::io::Read;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pkt<'a> {
    /// `0000`
    Flush,
    /// `0001` (v2)
    Delim,
    /// `0002` (v2)
    ResponseEnd,
    Data(&'a [u8]),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PktError {
    Malformed(&'static str),
    /// La réponse de josh est une annonce v2 : jamais relayée.
    NotV0,
    /// josh annonce une capacité qui permet de demander un objet non annoncé : josh non durci.
    NotHardened(String),
    TooLarge,
    Encoding(String),
}

impl std::fmt::Display for PktError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PktError::Malformed(m) => write!(f, "pkt-line mal formée : {m}"),
            PktError::NotV0 => write!(f, "annonce de josh en protocole v2, attendu v0"),
            PktError::NotHardened(c) => write!(
                f,
                "josh-proxy non durci : il annonce « {c} » (uploadpack.allowAnySHA1InWant, \
                 allowReachableSHA1InWant et allowTipSHA1InWant doivent être à false)"
            ),
            PktError::TooLarge => write!(f, "corps trop volumineux"),
            PktError::Encoding(e) => write!(f, "corps illisible : {e}"),
        }
    }
}

impl std::error::Error for PktError {}

/// Découpe un flux de pkt-lines complet.
pub fn parse(mut buf: &[u8]) -> Result<Vec<Pkt<'_>>, PktError> {
    let mut out = Vec::new();
    while !buf.is_empty() {
        if buf.len() < 4 {
            return Err(PktError::Malformed("longueur tronquée"));
        }
        let len = std::str::from_utf8(&buf[..4])
            .ok()
            .and_then(|s| usize::from_str_radix(s, 16).ok())
            .ok_or(PktError::Malformed("longueur non hexadécimale"))?;
        match len {
            0 => out.push(Pkt::Flush),
            1 => out.push(Pkt::Delim),
            2 => out.push(Pkt::ResponseEnd),
            3 => return Err(PktError::Malformed("longueur 3")),
            n => {
                if buf.len() < n {
                    return Err(PktError::Malformed("ligne tronquée"));
                }
                out.push(Pkt::Data(&buf[4..n]));
                buf = &buf[n..];
                continue;
            }
        }
        buf = &buf[4..];
    }
    Ok(out)
}

pub fn push_data(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(format!("{:04x}", data.len() + 4).as_bytes());
    out.extend_from_slice(data);
}

pub fn push_flush(out: &mut Vec<u8>) {
    out.extend_from_slice(b"0000");
}

/// Capacités qui trahissent un josh non durci : git les annonce dès qu'un des trois
/// réglages `uploadpack.*SHA1InWant` est vrai (`allowAnySHA1InWant` les active toutes deux).
const UNSAFE_CAPS: &[&str] = &["allow-tip-sha1-in-want", "allow-reachable-sha1-in-want"];

const ZERO_ID: &str = "0000000000000000000000000000000000000000";

fn is_hex40(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Annonce réécrite pour le client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advertisement {
    pub body: Vec<u8>,
    /// Identifiant de la vue annoncée sous `refs/heads/<branche>` (`None` : vue vide).
    pub tip: Option<String>,
}

/// Réécrit l'annonce v0 de l'adresse épinglée `…@<head><filtre>.git` : josh y annonce
/// `HEAD` et `refs/heads/_<head>` ; le client ne reçoit que `HEAD` (symbolique vers
/// `refs/heads/<branch>`) et `refs/heads/<branch>`, avec l'identifiant de la vue.
/// Toute autre référence est retirée. Échoue (fermé) sur une annonce v2, une annonce
/// mal formée ou une capacité de josh non durci.
pub fn rewrite_advertisement(
    input: &[u8],
    head: &str,
    branch: &str,
) -> Result<Advertisement, PktError> {
    let pkts = parse(input)?;
    let mut it = pkts.into_iter().peekable();
    let mut out = Vec::new();

    // En-tête « smart HTTP » : `# service=git-upload-pack` puis flush.
    if let Some(Pkt::Data(d)) = it.peek() {
        if d.starts_with(b"# service=") {
            if *d != b"# service=git-upload-pack\n" {
                return Err(PktError::Malformed("service inattendu"));
            }
            push_data(&mut out, d);
            it.next();
            if it.next() != Some(Pkt::Flush) {
                return Err(PktError::Malformed("flush attendu après le service"));
            }
            push_flush(&mut out);
        }
    }

    let pinned_ref = format!("refs/heads/_{head}");
    let mut caps: Option<String> = None;
    let mut tip: Option<String> = None;
    let mut ended = false;
    for pkt in it.by_ref() {
        let d = match pkt {
            Pkt::Flush => {
                ended = true;
                break;
            }
            Pkt::Data(d) => d,
            _ => return Err(PktError::Malformed("paquet spécial dans l'annonce")),
        };
        if d.starts_with(b"version ") {
            return Err(PktError::NotV0);
        }
        let line = std::str::from_utf8(d).map_err(|_| PktError::Malformed("non UTF-8"))?;
        let line = line.strip_suffix('\n').unwrap_or(line);
        let (refpart, c) = match line.split_once('\0') {
            Some((r, c)) => (r, Some(c)),
            None => (line, None),
        };
        if let Some(c) = c {
            if caps.is_some() {
                return Err(PktError::Malformed("capacités annoncées deux fois"));
            }
            caps = Some(c.to_string());
        } else if caps.is_none() {
            return Err(PktError::Malformed("première référence sans capacités"));
        }
        let (id, name) = refpart
            .split_once(' ')
            .ok_or(PktError::Malformed("ligne de référence"))?;
        if !is_hex40(id) {
            return Err(PktError::Malformed("identifiant de référence"));
        }
        if name == pinned_ref {
            tip = Some(id.to_ascii_lowercase());
        }
    }
    if !ended || it.next().is_some() {
        return Err(PktError::Malformed("fin d'annonce"));
    }
    let caps = caps.ok_or(PktError::Malformed("annonce sans capacités"))?;
    let mut kept: Vec<&str> = Vec::new();
    for c in caps.split(' ').filter(|c| !c.is_empty()) {
        if UNSAFE_CAPS.contains(&c) {
            return Err(PktError::NotHardened(c.to_string()));
        }
        if !c.starts_with("symref=") {
            kept.push(c);
        }
    }
    match &tip {
        Some(v) => {
            let symref = format!("symref=HEAD:refs/heads/{branch}");
            kept.push(&symref);
            push_data(
                &mut out,
                format!("{v} HEAD\0{}\n", kept.join(" ")).as_bytes(),
            );
            push_data(&mut out, format!("{v} refs/heads/{branch}\n").as_bytes());
        }
        None => push_data(
            &mut out,
            format!("{ZERO_ID} capabilities^{{}}\0{}\n", kept.join(" ")).as_bytes(),
        ),
    }
    push_flush(&mut out);
    Ok(Advertisement { body: out, tip })
}

/// Demande d'objets (`POST …/git-upload-pack`) lue par la passerelle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadRequest {
    /// v0 : identifiants demandés (`want <id>`), en minuscules.
    V0 { wants: Vec<String> },
    /// Commande v2 (`command=…`) : refusée, la passerelle ne parle que v0.
    V2,
}

pub fn parse_upload_request(body: &[u8]) -> Result<UploadRequest, PktError> {
    let mut wants = Vec::new();
    for pkt in parse(body)? {
        let Pkt::Data(d) = pkt else { continue };
        if d.starts_with(b"command=") {
            return Ok(UploadRequest::V2);
        }
        if let Some(rest) = d.strip_prefix(b"want ") {
            let id = rest
                .get(..40)
                .and_then(|s| std::str::from_utf8(s).ok())
                .filter(|s| is_hex40(s))
                .ok_or(PktError::Malformed("ligne want"))?;
            let id = id.to_ascii_lowercase();
            if !wants.contains(&id) {
                wants.push(id);
            }
        }
    }
    Ok(UploadRequest::V0 { wants })
}

/// Décode un corps selon son `Content-Encoding` (aucun, `gzip`), sans dépasser `limit`.
pub fn decode_body(body: &[u8], encoding: Option<&str>, limit: usize) -> Result<Vec<u8>, PktError> {
    match encoding.map(|e| e.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") | Some("identity") => {
            if body.len() > limit {
                return Err(PktError::TooLarge);
            }
            Ok(body.to_vec())
        }
        Some("gzip") | Some("x-gzip") => {
            let mut out = Vec::new();
            flate2::read::GzDecoder::new(body)
                .take(limit as u64 + 1)
                .read_to_end(&mut out)
                .map_err(|e| PktError::Encoding(e.to_string()))?;
            if out.len() > limit {
                return Err(PktError::TooLarge);
            }
            Ok(out)
        }
        Some(other) => Err(PktError::Encoding(format!(
            "Content-Encoding non pris en charge : {other}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "b60c6105f24a0327f5dbdc3d691a901c59ca38ed";
    const V: &str = "efd43491cd81dd370ec063bda4aa24830201be8b";
    const CAPS: &str =
        "multi_ack thin-pack side-band side-band-64k ofs-delta shallow deepen-since \
        deepen-not deepen-relative no-progress include-tag multi_ack_detailed no-done \
        object-format=sha1 agent=git/2.50.0-Linux";

    fn pkts(lines: &[Option<&str>]) -> Vec<u8> {
        let mut out = Vec::new();
        for l in lines {
            match l {
                Some(s) => push_data(&mut out, s.as_bytes()),
                None => push_flush(&mut out),
            }
        }
        out
    }

    /// Annonce v0 réelle de josh r26.08.28 durci sur `…@<H><filtre>.git`.
    fn josh_pinned(extra_caps: &str, extra_refs: &[&str]) -> Vec<u8> {
        let first = format!("{V} HEAD\0{CAPS}{extra_caps} symref=HEAD:refs/heads/_{H}\n");
        let pinned = format!("{V} refs/heads/_{H}\n");
        let mut lines = vec![
            Some("# service=git-upload-pack\n"),
            None,
            Some(first.as_str()),
            Some(pinned.as_str()),
        ];
        lines.extend(extra_refs.iter().map(|r| Some(*r)));
        lines.push(None);
        pkts(&lines)
    }

    fn refs_of(body: &[u8]) -> Vec<String> {
        parse(body)
            .unwrap()
            .into_iter()
            .filter_map(|p| match p {
                Pkt::Data(d) => Some(String::from_utf8(d.to_vec()).unwrap()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn parse_round_trip() {
        let b = pkts(&[Some("a\n"), None, Some("bc")]);
        assert_eq!(b, b"0006a\n00000006bc");
        assert_eq!(
            parse(&b).unwrap(),
            vec![Pkt::Data(b"a\n"), Pkt::Flush, Pkt::Data(b"bc")]
        );
        assert!(parse(b"00").is_err());
        assert!(parse(b"zzzz").is_err());
        assert!(parse(b"0009abc").is_err());
        assert!(parse(b"0003").is_err());
    }

    #[test]
    fn advertisement_v0_only_branch_under_its_name() {
        let tag = format!("{H} refs/tags/v1\n");
        let other = format!("{V} refs/heads/brouillon\n");
        let a = rewrite_advertisement(&josh_pinned("", &[&tag, &other]), H, "main").unwrap();
        assert_eq!(a.tip.as_deref(), Some(V));
        let lines = refs_of(&a.body);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "# service=git-upload-pack\n");
        assert_eq!(
            lines[1],
            format!("{V} HEAD\0{CAPS} symref=HEAD:refs/heads/main\n")
        );
        assert_eq!(lines[2], format!("{V} refs/heads/main\n"));
        let s = String::from_utf8_lossy(&a.body);
        assert!(!s.contains(&format!("_{H}")));
        assert!(!s.contains("refs/tags") && !s.contains("brouillon"));
        assert!(a.body.ends_with(b"0000"));
    }

    #[test]
    fn advertisement_without_service_header() {
        let first = format!("{V} HEAD\0{CAPS} symref=HEAD:refs/heads/_{H}\n");
        let pinned = format!("{V} refs/heads/_{H}\n");
        let b = pkts(&[Some(&first), Some(&pinned), None]);
        let a = rewrite_advertisement(&b, H, "prod").unwrap();
        let lines = refs_of(&a.body);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with(" symref=HEAD:refs/heads/prod\n"));
        assert_eq!(lines[1], format!("{V} refs/heads/prod\n"));
    }

    #[test]
    fn advertisement_ignores_other_pins() {
        // Une référence épinglée sur un autre commit n'est jamais annoncée.
        let other = "1111111111111111111111111111111111111111";
        let first = format!("{V} HEAD\0{CAPS}\n");
        let wrong = format!("{V} refs/heads/_{other}\n");
        let b = pkts(&[
            Some("# service=git-upload-pack\n"),
            None,
            Some(&first),
            Some(&wrong),
            None,
        ]);
        let a = rewrite_advertisement(&b, H, "main").unwrap();
        assert_eq!(a.tip, None);
        let lines = refs_of(&a.body);
        assert_eq!(lines[1], format!("{ZERO_ID} capabilities^{{}}\0{CAPS}\n"));
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn advertisement_empty_view() {
        let first = format!("{ZERO_ID} capabilities^{{}}\0{CAPS}\n");
        let b = pkts(&[
            Some("# service=git-upload-pack\n"),
            None,
            Some(&first),
            None,
        ]);
        let a = rewrite_advertisement(&b, H, "main").unwrap();
        assert_eq!(a.tip, None);
        assert_eq!(refs_of(&a.body)[1], first);
    }

    #[test]
    fn advertisement_refuses_unhardened_josh() {
        for cap in ["allow-tip-sha1-in-want", "allow-reachable-sha1-in-want"] {
            let err = rewrite_advertisement(&josh_pinned(&format!(" {cap}"), &[]), H, "main")
                .unwrap_err();
            assert_eq!(err, PktError::NotHardened(cap.to_string()));
        }
    }

    #[test]
    fn advertisement_refuses_v2_and_garbage() {
        let v2 = pkts(&[
            Some("# service=git-upload-pack\n"),
            None,
            Some("version 2\n"),
            Some("ls-refs=unborn\n"),
            Some("fetch=shallow wait-for-done\n"),
            None,
        ]);
        assert_eq!(rewrite_advertisement(&v2, H, "main"), Err(PktError::NotV0));
        let v2_bare = pkts(&[Some("version 2\n"), Some("ls-refs\n"), None]);
        assert_eq!(
            rewrite_advertisement(&v2_bare, H, "main"),
            Err(PktError::NotV0)
        );
        let mut truncated = josh_pinned("", &[]);
        truncated.truncate(truncated.len() - 4);
        assert!(rewrite_advertisement(&truncated, H, "main").is_err());
        assert!(rewrite_advertisement(b"not pkt", H, "main").is_err());
        let receive = pkts(&[Some("# service=git-receive-pack\n"), None, None]);
        assert!(rewrite_advertisement(&receive, H, "main").is_err());
    }

    fn upload_v0(wants: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, w) in wants.iter().enumerate() {
            let line = if i == 0 {
                format!("want {w} multi_ack_detailed side-band-64k thin-pack ofs-delta agent=git/2.55.0\n")
            } else {
                format!("want {w}\n")
            };
            push_data(&mut out, line.as_bytes());
        }
        push_data(&mut out, b"deepen 1\n");
        push_flush(&mut out);
        push_data(&mut out, format!("have {H}\n").as_bytes());
        push_data(&mut out, b"done\n");
        out
    }

    #[test]
    fn upload_request_wants_v0() {
        let up = V.to_ascii_uppercase();
        let b = upload_v0(&[V, H, &up]);
        assert_eq!(
            parse_upload_request(&b).unwrap(),
            UploadRequest::V0 {
                wants: vec![V.to_string(), H.to_string()]
            }
        );
        let mut bad = Vec::new();
        push_data(&mut bad, b"want 1234\n");
        assert!(parse_upload_request(&bad).is_err());
    }

    #[test]
    fn upload_request_v2_detected() {
        // Ce qu'enverrait un client v2 (ls-refs avec ref-prefix) : jamais relayé.
        let mut b = Vec::new();
        push_data(&mut b, b"command=ls-refs\n");
        push_data(&mut b, b"agent=git/2.55.0\n");
        b.extend_from_slice(b"0001");
        push_data(&mut b, b"peel\n");
        push_data(&mut b, b"symrefs\n");
        push_data(&mut b, b"ref-prefix HEAD\n");
        push_data(&mut b, b"ref-prefix refs/heads/\n");
        push_flush(&mut b);
        assert_eq!(parse_upload_request(&b).unwrap(), UploadRequest::V2);
    }

    #[test]
    fn gzip_request_body() {
        use flate2::write::GzEncoder;
        use std::io::Write;
        let plain = upload_v0(&[V]);
        let mut enc = GzEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(&plain).unwrap();
        let gz = enc.finish().unwrap();
        assert_eq!(decode_body(&gz, Some("gzip"), 1 << 20).unwrap(), plain);
        assert_eq!(decode_body(&plain, None, 1 << 20).unwrap(), plain);
        assert_eq!(decode_body(&gz, Some("gzip"), 10), Err(PktError::TooLarge));
        assert!(decode_body(&plain, Some("gzip"), 1 << 20).is_err());
        assert!(decode_body(&plain, Some("br"), 1 << 20).is_err());
        assert_eq!(decode_body(&plain, None, 3), Err(PktError::TooLarge));
    }
}
