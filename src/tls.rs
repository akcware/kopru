//! Just enough TLS to find the server name in a ClientHello and cut the record around it.

/// Byte range of the host name inside `record` (which starts at the 5-byte record header).
pub fn sni_range(record: &[u8]) -> Option<std::ops::Range<usize>> {
    let u8_at = |p: usize| record.get(p).map(|b| *b as usize);
    let u16_at = |p: usize| Some(u8_at(p)? << 8 | u8_at(p + 1)?);

    if u8_at(0)? != 0x16 || u8_at(5)? != 0x01 {
        return None;
    }
    let mut p = 5 + 4 + 2 + 32; // record header, handshake header, version, random
    p += 1 + u8_at(p)?; // session id
    p += 2 + u16_at(p)?; // cipher suites
    p += 1 + u8_at(p)?; // compression methods
    let end = p + 2 + u16_at(p)?;
    p += 2;
    while p + 4 <= end {
        let (kind, len) = (u16_at(p)?, u16_at(p + 2)?);
        p += 4;
        if kind == 0 {
            // list length (2), entry type (1), name length (2), name
            let start = p + 5;
            let range = start..start + u16_at(p + 3)?;
            return (u8_at(p + 2)? == 0 && !range.is_empty() && range.end <= record.len())
                .then_some(range);
        }
        p += len;
    }
    None
}

/// Re-frames one TLS record as several, cutting its bytes at `cuts` (offsets into `record`,
/// ascending). The handshake message is unchanged; only the record framing differs.
pub fn split_record(record: &[u8], cuts: &[usize]) -> Vec<Vec<u8>> {
    let mut out = Vec::with_capacity(cuts.len() + 1);
    let mut from = 5;
    for &to in cuts.iter().chain([&record.len()]) {
        if to <= from || to > record.len() {
            continue;
        }
        let body = &record[from..to];
        let mut piece = Vec::with_capacity(body.len() + 5);
        piece.extend_from_slice(&record[..3]);
        piece.extend_from_slice(&(body.len() as u16).to_be_bytes());
        piece.extend_from_slice(body);
        out.push(piece);
        from = to;
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn hello(host: &str) -> Vec<u8> {
        let mut sni = vec![0, 0];
        sni.extend(((host.len() + 5) as u16).to_be_bytes());
        sni.extend(((host.len() + 3) as u16).to_be_bytes());
        sni.push(0);
        sni.extend((host.len() as u16).to_be_bytes());
        sni.extend(host.as_bytes());
        let mut ext = vec![0, 0x17, 0, 0]; // an extension before it
        ext.extend(sni);

        let mut body = vec![3, 3];
        body.extend([7; 32]);
        body.extend([4, 1, 2, 3, 4]); // session id
        body.extend([0, 2, 0x13, 0x01]);
        body.extend([1, 0]);
        body.extend((ext.len() as u16).to_be_bytes());
        body.extend(ext);

        let mut hs = vec![1, 0];
        hs.extend((body.len() as u16).to_be_bytes());
        hs.extend(body);
        let mut rec = vec![0x16, 3, 1];
        rec.extend((hs.len() as u16).to_be_bytes());
        rec.extend(hs);
        rec
    }

    #[test]
    fn finds_the_host() {
        let h = hello("updates.discord.com");
        assert_eq!(&h[sni_range(&h).unwrap()], b"updates.discord.com");
    }

    #[test]
    fn never_panics_on_truncated_or_foreign_data() {
        let h = hello("discord.com");
        for n in 0..h.len() {
            let _ = sni_range(&h[..n]);
        }
        assert_eq!(sni_range(b"GET / HTTP/1.1\r\n"), None);
        assert_eq!(sni_range(&[0x16; 600]), None);
    }

    #[test]
    fn split_keeps_the_handshake_and_hides_the_name() {
        let h = hello("discord.com");
        let at = sni_range(&h).unwrap().start + 1;
        let parts = split_record(&h, &[at, at + 4]);
        assert_eq!(parts.len(), 3);
        let mut joined = Vec::new();
        for p in &parts {
            assert_eq!(p[..3], h[..3]);
            assert_eq!(u16::from_be_bytes([p[3], p[4]]) as usize, p.len() - 5);
            assert!(!p.windows(11).any(|w| w == b"discord.com"));
            joined.extend_from_slice(&p[5..]);
        }
        assert_eq!(joined, h[5..]);
    }
}
