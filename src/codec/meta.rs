//! Metadata: EXIF (camera, date, location, ...) and XMP, read from the source and written
//! into the result as the Metadata setting says. Location is removed in place: its values
//! are zeroed or blanked without moving anything else, so every other field stays valid.

/// What to keep from the source.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Keep {
    /// Everything: camera, date, location, edits.
    #[default]
    All,
    /// Everything except GPS position.
    AllButLocation,
    /// Only the colour profile; EXIF and XMP are dropped.
    ColourOnly,
}

impl Keep {
    pub const ALL: [(Keep, &str, &str); 3] = [
        (Keep::All, "all", "All"),
        (Keep::AllButLocation, "no_location", "All except location"),
        (Keep::ColourOnly, "colour", "Colour profile only"),
    ];

    pub fn key(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|k| k.0 == self)
            .map_or("all", |k| k.1)
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.iter().find(|k| k.1 == key).map(|k| k.0)
    }
}

/// The source's metadata. `exif` is the TIFF-structured block (starting "II" or "MM"),
/// `xmp` the XML packet.
#[derive(Clone, Default)]
pub struct Metadata {
    pub exif: Option<Vec<u8>>,
    pub xmp: Option<Vec<u8>>,
}

impl Metadata {
    pub fn new(exif: Option<Vec<u8>>, xmp: Option<Vec<u8>>) -> Self {
        Self {
            exif: exif.and_then(|e| tiff(&e).map(<[u8]>::to_vec)),
            xmp: xmp.filter(|x| !x.is_empty()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.exif.is_none() && self.xmp.is_none()
    }

    /// What goes into a result. `rotated`: the pixels were already turned upright, so the
    /// EXIF orientation must say "upright" or viewers would turn them a second time.
    pub fn prepared(&self, keep: Keep, rotated: bool) -> Metadata {
        if keep == Keep::ColourOnly {
            return Metadata::default();
        }
        let mut exif = self.exif.clone();
        let mut xmp = self.xmp.clone();
        if let Some(e) = &mut exif {
            if keep == Keep::AllButLocation {
                scrub_gps(e);
            }
            if rotated {
                set_upright(e);
            }
        }
        if let Some(x) = &mut xmp {
            if keep == Keep::AllButLocation {
                blank_xmp_gps(x);
            }
            if rotated {
                set_xmp_upright(x);
            }
        }
        Metadata { exif, xmp }
    }
}

/// The TIFF part of an EXIF block, skipping a leading "Exif\0\0" or 4-byte offset if present.
fn tiff(exif: &[u8]) -> Option<&[u8]> {
    let starts = |b: &[u8]| b.starts_with(b"II*\0") || b.starts_with(b"MM\0*");
    if starts(exif) {
        Some(exif)
    } else if exif.starts_with(b"Exif\0\0") && starts(&exif[6..]) {
        Some(&exif[6..])
    } else if exif.len() > 4 && starts(&exif[4..]) {
        Some(&exif[4..])
    } else {
        None
    }
}

struct Tiff<'a> {
    data: &'a [u8],
    little: bool,
}

impl Tiff<'_> {
    fn u16(&self, at: usize) -> Option<u16> {
        let b: [u8; 2] = self.data.get(at..at + 2)?.try_into().ok()?;
        Some(if self.little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }
    fn u32(&self, at: usize) -> Option<u32> {
        let b: [u8; 4] = self.data.get(at..at + 4)?.try_into().ok()?;
        Some(if self.little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }
    /// Byte position of an IFD0 entry with this tag.
    fn ifd0_entry(&self, tag: u16) -> Option<usize> {
        let ifd = self.u32(4)? as usize;
        let count = self.u16(ifd)? as usize;
        (0..count)
            .map(|i| ifd + 2 + i * 12)
            .find(|&at| self.u16(at) == Some(tag))
    }
}

/// Size in bytes of one value of each TIFF type.
fn type_size(kind: u16) -> usize {
    match kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 => 4,
        5 | 10 | 12 => 8,
        _ => 1,
    }
}

/// Zeroes every GPS field and its values, and leaves an empty GPS directory behind.
/// Returns true when there was one.
fn scrub_gps(exif: &mut [u8]) -> bool {
    let little = exif.starts_with(b"II");
    let (gps, entries) = {
        let t = Tiff { data: exif, little };
        let Some(pointer) = t.ifd0_entry(0x8825) else {
            return false;
        };
        let Some(gps) = t.u32(pointer + 8).map(|v| v as usize) else {
            return false;
        };
        let Some(count) = t.u16(gps) else {
            return false;
        };
        // Values longer than 4 bytes live elsewhere: zero those too.
        let mut outside = Vec::new();
        for i in 0..count as usize {
            let at = gps + 2 + i * 12;
            let (Some(kind), Some(n), Some(offset)) = (t.u16(at + 2), t.u32(at + 4), t.u32(at + 8))
            else {
                break;
            };
            let len = type_size(kind) * n as usize;
            if len > 4 {
                outside.push((offset as usize, len));
            }
        }
        (gps, (count as usize, outside))
    };
    let (count, outside) = entries;
    for (offset, len) in outside {
        if let Some(bytes) = exif.get_mut(offset..offset + len) {
            bytes.fill(0);
        }
    }
    if let Some(bytes) = exif.get_mut(gps..gps + 2 + count * 12) {
        bytes.fill(0); // entry count 0, entries zeroed
    }
    true
}

/// Sets the orientation tag to 1 (upright), if present.
fn set_upright(exif: &mut [u8]) {
    let little = exif.starts_with(b"II");
    let at = Tiff { data: exif, little }.ifd0_entry(0x0112);
    if let Some(at) = at
        && let Some(v) = exif.get_mut(at + 8..at + 10)
    {
        v.copy_from_slice(&if little {
            1u16.to_le_bytes()
        } else {
            1u16.to_be_bytes()
        });
    }
}

/// Replaces every exif:GPS… attribute and element with spaces of the same length.
fn blank_xmp_gps(xmp: &mut [u8]) {
    let mut i = 0;
    while let Some(found) = find(&xmp[i..], b"exif:GPS") {
        let start = i + found;
        let opened_element = start > 0 && xmp[start - 1] == b'<';
        let end = if opened_element {
            // <exif:GPSLatitude>…</exif:GPSLatitude> (or a self-closing element)
            let name_end = start
                + xmp[start..]
                    .iter()
                    .position(|&c| !c.is_ascii_alphanumeric() && c != b':')
                    .unwrap_or(0);
            let name = xmp[start..name_end].to_vec();
            let mut close = b"</".to_vec();
            close.extend_from_slice(&name);
            close.push(b'>');
            match find(&xmp[name_end..], &close) {
                Some(p) => name_end + p + close.len(),
                None => {
                    name_end
                        + xmp[name_end..]
                            .iter()
                            .position(|&c| c == b'>')
                            .map_or(0, |p| p + 1)
                }
            }
        } else {
            // exif:GPSLatitude="…"
            let Some(q1) = xmp[start..].iter().position(|&c| c == b'"') else {
                break;
            };
            let Some(q2) = xmp[start + q1 + 1..].iter().position(|&c| c == b'"') else {
                break;
            };
            start + q1 + 1 + q2 + 1
        };
        let from = if opened_element { start - 1 } else { start };
        xmp[from..end].fill(b' ');
        i = end.max(start + 1);
    }
}

/// tiff:Orientation="6" → "1" (any digit), so it matches the upright pixels.
fn set_xmp_upright(xmp: &mut [u8]) {
    for pattern in [&b"tiff:Orientation=\""[..], &b"<tiff:Orientation>"[..]] {
        if let Some(p) = find(xmp, pattern)
            && let Some(d) = xmp.get_mut(p + pattern.len())
            && d.is_ascii_digit()
        {
            *d = b'1';
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

// ---- JPEG ----

/// Inserts EXIF and XMP segments into a JPEG made by an encoder, after its first segments
/// (SOI and the JFIF header).
pub fn into_jpeg(jpeg: &[u8], meta: &Metadata) -> Vec<u8> {
    if meta.is_empty() || !jpeg.starts_with(&[0xFF, 0xD8]) {
        return jpeg.to_vec();
    }
    let mut at = 2;
    // Keep JFIF (APP0) first, as the standard asks.
    if jpeg.get(at..at + 2) == Some(&[0xFF, 0xE0])
        && let Some(len) = jpeg
            .get(at + 2..at + 4)
            .map(|b| u16::from_be_bytes([b[0], b[1]]) as usize)
    {
        at += 2 + len;
    }
    let mut out = Vec::with_capacity(jpeg.len() + 64 * 1024);
    out.extend_from_slice(&jpeg[..at]);
    if let Some(e) = &meta.exif {
        segment(&mut out, 0xE1, &[b"Exif\0\0", e.as_slice()].concat());
    }
    if let Some(x) = &meta.xmp {
        segment(
            &mut out,
            0xE1,
            &[&b"http://ns.adobe.com/xap/1.0/\0"[..], x].concat(),
        );
    }
    out.extend_from_slice(&jpeg[at..]);
    out
}

fn segment(out: &mut Vec<u8>, marker: u8, data: &[u8]) {
    // A segment holds at most 65533 bytes; longer blocks cannot be stored this way.
    if data.len() + 2 > 0xFFFF {
        return;
    }
    out.extend_from_slice(&[0xFF, marker]);
    out.extend_from_slice(&((data.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(data);
}

/// A copy of a JPEG with its metadata segments kept, scrubbed or dropped as `keep` says;
/// the image data is untouched. The colour profile (APP2 ICC) always stays.
pub fn filter_jpeg(jpeg: &[u8], keep: Keep) -> Vec<u8> {
    let mut out = Vec::with_capacity(jpeg.len());
    if !jpeg.starts_with(&[0xFF, 0xD8]) {
        return jpeg.to_vec();
    }
    out.extend_from_slice(&jpeg[..2]);
    let mut at = 2;
    while at + 4 <= jpeg.len() && jpeg[at] == 0xFF {
        let marker = jpeg[at + 1];
        // Start of scan: the rest is image data.
        if marker == 0xDA {
            break;
        }
        let len = u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]) as usize;
        let end = (at + 2 + len).min(jpeg.len());
        let mut seg = jpeg[at..end].to_vec();
        let body = 4;
        let is_exif = marker == 0xE1 && seg[body..].starts_with(b"Exif\0\0");
        let is_xmp = marker == 0xE1 && seg[body..].starts_with(b"http://ns.adobe.com/");
        let is_metadata = is_exif || is_xmp || marker == 0xED /* IPTC */ || marker == 0xFE /* comment */;
        let drop = keep == Keep::ColourOnly && is_metadata;
        if !drop {
            if keep == Keep::AllButLocation {
                if is_exif {
                    scrub_gps(&mut seg[body + 6..]);
                } else if is_xmp {
                    blank_xmp_gps(&mut seg[body..]);
                }
            }
            out.extend_from_slice(&seg);
        }
        at = end;
    }
    out.extend_from_slice(&jpeg[at..]);
    out
}

/// The metadata segments of a source JPEG (APP1-15 and comments, not JFIF), in order,
/// to copy into a repacked version.
pub fn jpeg_segments(jpeg: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 2;
    while at + 4 <= jpeg.len() && jpeg[at] == 0xFF {
        let marker = jpeg[at + 1];
        if marker == 0xDA {
            break;
        }
        let len = u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]) as usize;
        let end = (at + 2 + len).min(jpeg.len());
        if (0xE1..=0xEF).contains(&marker) || marker == 0xFE {
            out.extend_from_slice(&jpeg[at..end]);
        }
        at = end;
    }
    out
}

/// Replaces the metadata segments of an encoder's JPEG with `segments`, placed after JFIF.
pub fn with_segments(jpeg: &[u8], segments: &[u8]) -> Vec<u8> {
    let mut head = 2;
    if jpeg.get(2..4) == Some(&[0xFF, 0xE0]) {
        head += 2 + u16::from_be_bytes([jpeg[4], jpeg[5]]) as usize;
    }
    let mut out = Vec::with_capacity(jpeg.len() + segments.len());
    out.extend_from_slice(&jpeg[..head]);
    out.extend_from_slice(segments);
    // Drop the encoder's own APPn segments (an ICC copy, for example): the source's are used.
    let mut at = head;
    while at + 4 <= jpeg.len()
        && jpeg[at] == 0xFF
        && ((0xE1..=0xEF).contains(&jpeg[at + 1]) || jpeg[at + 1] == 0xFE)
    {
        at += 2 + u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]) as usize;
    }
    out.extend_from_slice(&jpeg[at..]);
    out
}

/// Little-endian TIFF: IFD0 with Orientation=6 and a GPS pointer; GPS IFD with a latitude
/// (3 rationals, stored outside the entry: 50/1, 4/1, 1234/100).
#[cfg(test)]
pub fn sample_exif() -> Vec<u8> {
    let mut t = b"II*\0".to_vec();
    t.extend(8u32.to_le_bytes()); // IFD0 at 8
    t.extend(2u16.to_le_bytes()); // 2 entries
    t.extend(0x0112u16.to_le_bytes());
    t.extend(3u16.to_le_bytes());
    t.extend(1u32.to_le_bytes());
    t.extend(6u32.to_le_bytes()); // orientation 6
    t.extend(0x8825u16.to_le_bytes());
    t.extend(4u16.to_le_bytes());
    t.extend(1u32.to_le_bytes());
    t.extend(38u32.to_le_bytes()); // GPS IFD at 38
    t.extend(0u32.to_le_bytes()); // no next IFD (ends at 38)
    t.extend(1u16.to_le_bytes()); // GPS: 1 entry
    t.extend(2u16.to_le_bytes()); // GPSLatitude
    t.extend(5u16.to_le_bytes()); // rational
    t.extend(3u32.to_le_bytes());
    t.extend(56u32.to_le_bytes()); // values at 56
    t.extend(0u32.to_le_bytes()); // next IFD (ends at 56)
    for v in [50u32, 1, 4, 1, 1234, 100] {
        t.extend(v.to_le_bytes());
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        sample_exif()
    }

    #[test]
    fn location_is_removed_and_orientation_reset() {
        let m = Metadata::new(Some([b"Exif\0\0".as_slice(), &sample()].concat()), None);
        let kept = m.prepared(Keep::All, false).exif.unwrap();
        assert_eq!(kept, sample());
        let out = m.prepared(Keep::AllButLocation, true).exif.unwrap();
        assert_eq!(out.len(), sample().len());
        assert!(out[56..80].iter().all(|&b| b == 0), "coordinates zeroed");
        assert_eq!(&out[38..40], &[0, 0], "GPS directory empty");
        assert_eq!(&out[18..20], &1u16.to_le_bytes(), "orientation upright");
        assert!(m.prepared(Keep::ColourOnly, false).is_empty());
    }

    #[test]
    fn xmp_location_is_blanked() {
        let xmp = br#"<x:xmpmeta><rdf:Description exif:GPSLatitude="50,4N" tiff:Orientation="6" a="b"><exif:GPSLongitude>19,2E</exif:GPSLongitude></rdf:Description></x:xmpmeta>"#;
        let m = Metadata::new(None, Some(xmp.to_vec()));
        let out = m.prepared(Keep::AllButLocation, true).xmp.unwrap();
        let text = String::from_utf8(out.clone()).unwrap();
        assert_eq!(out.len(), xmp.len());
        assert!(!text.contains("GPS") && !text.contains("50,4N") && !text.contains("19,2E"));
        assert!(text.contains(r#"tiff:Orientation="1""#) && text.contains(r#"a="b""#));
    }

    #[test]
    fn jpeg_segments_are_filtered() {
        let mut jpeg = vec![0xFF, 0xD8];
        segment(
            &mut jpeg,
            0xE1,
            &[b"Exif\0\0".as_slice(), &sample()].concat(),
        );
        segment(&mut jpeg, 0xE2, b"ICC_PROFILE\0xyz");
        jpeg.extend([0xFF, 0xDA, 0, 2, 1, 2, 3, 0xFF, 0xD9]);
        let none = filter_jpeg(&jpeg, Keep::ColourOnly);
        assert!(find(&none, b"Exif").is_none() && find(&none, b"ICC_PROFILE").is_some());
        let scrubbed = filter_jpeg(&jpeg, Keep::AllButLocation);
        assert_eq!(scrubbed.len(), jpeg.len());
        assert!(scrubbed.ends_with(&[1, 2, 3, 0xFF, 0xD9]));
    }
}
