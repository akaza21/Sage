use super::Malformed;

pub(super) struct Utf8Validator {
    remaining: u8,
    min: u8,
    max: u8,
}

impl Utf8Validator {
    pub(super) fn new() -> Self {
        Self::expecting(0, 0x80, 0xbf)
    }

    fn expecting(remaining: u8, min: u8, max: u8) -> Self {
        Self {
            remaining,
            min,
            max,
        }
    }

    pub(super) fn is_complete(&self) -> bool {
        self.remaining == 0
    }

    pub(super) fn feed(&mut self, byte: u8) -> Result<(), Malformed> {
        *self = if self.remaining > 0 {
            if byte < self.min || byte > self.max {
                return Err(Malformed);
            }
            Self::expecting(self.remaining - 1, 0x80, 0xbf)
        } else {
            match byte {
                0..=0x7f => return Ok(()),
                0xc2..=0xdf => Self::expecting(1, 0x80, 0xbf),
                0xe0 => Self::expecting(2, 0xa0, 0xbf),
                0xed => Self::expecting(2, 0x80, 0x9f),
                0xe1..=0xef => Self::expecting(2, 0x80, 0xbf),
                0xf0 => Self::expecting(3, 0x90, 0xbf),
                0xf1..=0xf3 => Self::expecting(3, 0x80, 0xbf),
                0xf4 => Self::expecting(3, 0x80, 0x8f),
                _ => return Err(Malformed),
            }
        };
        Ok(())
    }
}
