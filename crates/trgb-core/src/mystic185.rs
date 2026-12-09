//! Report 0x52 on MSI MS-7D78. Unselected zones retain their original bytes.

use crate::config::Headers;
use crate::engine::Effect;

pub const REPORT_ID: u8 = 0x52;
pub const REPORT_LEN: usize = 185;
pub const SAVE_OFFSET: usize = REPORT_LEN - 1;
pub const MSI_VENDOR_ID: u16 = 0x1462;
pub type Report = [u8; REPORT_LEN];

#[derive(Debug, Clone, Copy)]
enum Header {
    Jrgb1,
    Jrgb2,
    Jrainbow1,
    Jrainbow2,
    Onboard,
}

impl Header {
    fn enabled(self, headers: &Headers) -> bool {
        match self {
            Self::Jrgb1 => headers.jrgb1,
            Self::Jrgb2 => headers.jrgb2,
            Self::Jrainbow1 => headers.jrainbow1,
            Self::Jrainbow2 => headers.jrainbow2,
            Self::Onboard => headers.onboard,
        }
    }
}

#[derive(Debug)]
pub struct BoardLayout {
    pub product_id: u16,
    pub name: &'static str,
    zones: &'static [(usize, Header)],
}

pub static BOARDS: &[BoardLayout] = &[
    BoardLayout {
        product_id: 0x7D78,
        name: "MSI PRO B650-VC WIFI (MS-7D78)",
        zones: &[
            (1, Header::Jrgb1),
            (31, Header::Jrainbow1),
            (42, Header::Jrainbow2),
            (74, Header::Onboard),
            (84, Header::Onboard),
            (94, Header::Onboard),
            (104, Header::Onboard),
            (114, Header::Onboard),
            (124, Header::Onboard),
            (134, Header::Onboard),
            (144, Header::Onboard),
            (154, Header::Onboard),
            (164, Header::Onboard),
            (174, Header::Jrgb2),
        ],
    },
    BoardLayout {
        product_id: 0x7D67,
        name: "MSI PRO X670-P WIFI (MS-7D67)",
        // This PID's zones in OpenRGB's 185-byte driver. Preserve the
        // other slots, including JRGB2, until independently verified.
        zones: &[
            (1, Header::Jrgb1),
            (31, Header::Jrainbow1),
            (42, Header::Jrainbow2),
        ],
    },
];

impl BoardLayout {
    pub fn for_product(product_id: u16) -> Option<&'static Self> {
        BOARDS.iter().find(|board| board.product_id == product_id)
    }

    /// Paint a copy of the report originally read from the controller.
    pub fn paint(&self, report: &mut Report, headers: &Headers, effect: Effect, rgb: [u8; 3]) {
        for &(offset, header) in self.zones {
            if header.enabled(headers) {
                report[offset] = match effect {
                    Effect::Static => 1,
                    Effect::Flashing => 3,
                };
                report[offset + 1..offset + 4].copy_from_slice(&rgb);
                report[offset + 5..offset + 8].copy_from_slice(&rgb);
            }
        }
        report[SAVE_OFFSET] = 0;
    }

    pub(crate) fn can_change_byte(&self, index: usize) -> bool {
        self.zones.iter().any(|&(offset, _)| {
            (offset..offset + 4).contains(&index) || (offset + 5..offset + 8).contains(&index)
        })
    }
}

pub struct Mystic185;

impl Mystic185 {
    pub fn paint(report: &mut Report, headers: &Headers, effect: Effect, rgb: [u8; 3]) {
        BOARDS[0].paint(report, headers, effect, rgb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(text: &str) -> Report {
        text.lines()
            .flat_map(|line| line.split_once(": ").unwrap().1.split_whitespace())
            .map(|byte| u8::from_str_radix(byte, 16).unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap()
    }

    #[test]
    fn captured_report_only_changes_effect_and_colour_bytes() {
        let mut report = fixture(include_str!("../tests/fixtures/ms-7d78-report.hex"));
        assert_eq!(report[0], REPORT_ID);
        let original = report;
        report[SAVE_OFFSET] = 1;
        let rgb = [0xA3, 0x7A, 0x41];
        Mystic185::paint(&mut report, &Headers::default(), Effect::Flashing, rgb);

        let offsets = [
            1, 31, 42, 74, 84, 94, 104, 114, 124, 134, 144, 154, 164, 174,
        ];
        let mut expected = original;
        for offset in offsets {
            expected[offset] = 3;
            expected[offset + 1..offset + 4].copy_from_slice(&rgb);
            expected[offset + 5..offset + 8].copy_from_slice(&rgb);
        }
        expected[184] = 0;
        assert_eq!(report, expected);
    }

    #[test]
    fn unselected_headers_keep_their_original_bytes() {
        let headers = Headers {
            jrainbow1: false,
            jrainbow2: true,
            jrgb1: false,
            jrgb2: false,
            onboard: false,
        };
        let mut report = fixture(include_str!("../tests/fixtures/ms-7d78-report.hex"));
        let mut expected = report;
        Mystic185::paint(&mut report, &headers, Effect::Static, [20, 30, 40]);
        expected[42] = 1;
        expected[43..46].copy_from_slice(&[20, 30, 40]);
        expected[47..50].copy_from_slice(&[20, 30, 40]);
        expected[184] = 0;
        assert_eq!(report, expected);
    }

    #[test]
    fn only_supported_boards_have_layouts() {
        assert_eq!(
            BoardLayout::for_product(0x7D78).unwrap().name,
            "MSI PRO B650-VC WIFI (MS-7D78)"
        );
        assert!(BoardLayout::for_product(0x7D79).is_none());
    }

    #[test]
    fn x670_p_changes_only_its_approved_zones() {
        let mut report = fixture(include_str!("../tests/fixtures/ms-7d67-report.hex"));
        let mut expected = report;
        let layout = BoardLayout::for_product(0x7D67).unwrap();
        let colour = [0x00, 0xFF, 0x00];
        layout.paint(&mut report, &Headers::default(), Effect::Static, colour);
        for offset in [1, 31, 42] {
            expected[offset] = 1;
            expected[offset + 1..offset + 4].copy_from_slice(&colour);
            expected[offset + 5..offset + 8].copy_from_slice(&colour);
        }
        expected[SAVE_OFFSET] = 0;
        assert_eq!(report, expected);
        assert!(!layout.can_change_byte(74));
        assert!(!layout.can_change_byte(174));
    }
}
