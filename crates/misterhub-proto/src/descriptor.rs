//! Minimal HID report-descriptor parser: per report ID, the size of each report kind.

use std::collections::BTreeMap;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ReportSizes {
    /// Bytes including the report-ID byte (0 if the report kind is absent).
    pub input: usize,
    pub output: usize,
    pub feature: usize,
}

/// Returns report ID -> sizes. Report ID 0 means "no report IDs used".
pub fn parse(desc: &[u8]) -> BTreeMap<u8, ReportSizes> {
    let mut bits: BTreeMap<u8, [u32; 3]> = BTreeMap::new();
    let (mut size, mut count, mut id) = (0u32, 0u32, 0u8);
    let mut stack: Vec<(u32, u32, u8)> = Vec::new();
    let add = |total: &mut u32, size: u32, count: u32| {
        *total = total.saturating_add(size.saturating_mul(count));
    };
    let mut i = 0;
    while i < desc.len() {
        let prefix = desc[i];
        if prefix == 0xFE {
            // long item: skip
            let len = *desc.get(i + 1).unwrap_or(&0) as usize;
            i += 3 + len;
            continue;
        }
        let n = match prefix & 0x03 {
            3 => 4,
            k => k as usize,
        };
        let mut val = 0u32;
        for k in 0..n {
            val |= (*desc.get(i + 1 + k).unwrap_or(&0) as u32) << (8 * k);
        }
        match prefix & 0xFC {
            0x74 => size = val,                    // Report Size
            0x94 => count = val,                   // Report Count
            0x84 => id = val as u8,                // Report ID
            0xA4 => stack.push((size, count, id)), // Push
            0xB4 => {
                if let Some(s) = stack.pop() {
                    (size, count, id) = s;
                }
            }
            // Saturating: the numbers come from the device, and odd ones mustn't overflow.
            0x80 => add(&mut bits.entry(id).or_default()[0], size, count), // Input
            0x90 => add(&mut bits.entry(id).or_default()[1], size, count), // Output
            0xB0 => add(&mut bits.entry(id).or_default()[2], size, count), // Feature
            _ => {}
        }
        i += 1 + n;
    }
    bits.into_iter()
        .map(|(id, [inp, out, feat])| {
            let b = |bits: u32| {
                if bits == 0 {
                    0
                } else {
                    bits.div_ceil(8) as usize + 1
                }
            };
            (
                id,
                ReportSizes {
                    input: b(inp),
                    output: b(out),
                    feature: b(feat),
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor_style_descriptor() {
        // Usage Page (Vendor), Usage, Collection(App),
        //   Report ID 1, size 8, count 63, Input
        //   Report ID 2, size 8, count 63, Output
        //   Report ID 3, size 8, count 31, Feature
        // End Collection
        let d = [
            0x06, 0x00, 0xFF, 0x09, 0x01, 0xA1, 0x01, //
            0x85, 0x01, 0x75, 0x08, 0x95, 0x3F, 0x81, 0x02, //
            0x85, 0x02, 0x95, 0x3F, 0x91, 0x02, //
            0x85, 0x03, 0x95, 0x1F, 0xB1, 0x02, //
            0xC0,
        ];
        let m = parse(&d);
        assert_eq!(m[&1].input, 64);
        assert_eq!(m[&2].output, 64);
        assert_eq!(m[&3].feature, 32);
    }
}
