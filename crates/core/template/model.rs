#[derive(Default)]
pub struct Counter {
    value: u8,
}

impl Counter {
    pub const MAX: u8 = 10;

    pub fn value(&self) -> u8 {
        self.value
    }

    pub fn advance(&mut self) {
        if self.value == Self::MAX {
            self.reset();
        } else {
            self.value += 1;
        }
    }

    pub fn reset(&mut self) {
        self.value = 0;
    }
}

#[cfg(test)]
#[test]
fn completes_wraps_and_resets() {
    let mut counter = Counter::default();
    for expected in 0..=Counter::MAX {
        assert_eq!(counter.value(), expected);
        counter.advance();
    }
    assert_eq!(counter.value(), 0);
    counter.advance();
    counter.reset();
    assert_eq!(counter.value(), 0);
}
