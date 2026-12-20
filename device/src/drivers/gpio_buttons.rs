//! Arcade button debouncer (`GPIO 17` Red / `GPIO 27` Green, active-low pull-up)
//! and MAX98357A hardware shutdown (`GPIO 25` SD pin).

pub const GPIO_RED_BUTTON: u8 = 17;
pub const GPIO_GREEN_BUTTON: u8 = 27;
pub const GPIO_AMP_SHUTDOWN: u8 = 25;
pub const DEFAULT_DEBOUNCE_MS: u64 = 30;

/// Pure deterministic software debouncer (unit-tested on macOS, used on Pi 3B GPIO polling).
#[derive(Debug, Clone)]
pub struct ButtonDebouncer {
    debounce_ms: u64,
    stable_pressed: bool,
    last_raw: bool,
    changed_at_ms: u64,
}

impl ButtonDebouncer {
    pub fn new(debounce_ms: u64) -> Self {
        Self {
            debounce_ms,
            stable_pressed: false,
            last_raw: false,
            changed_at_ms: 0,
        }
    }

    /// Feeds the current raw reading (`true` when pin reads LOW on active-low switch).
    /// Returns `Some(new_pressed_state)` only when a debounced edge occurs.
    pub fn update(&mut self, raw_pressed: bool, now_ms: u64) -> Option<bool> {
        if raw_pressed != self.last_raw {
            self.last_raw = raw_pressed;
            self.changed_at_ms = now_ms;
            return None;
        }
        if raw_pressed != self.stable_pressed
            && now_ms.saturating_sub(self.changed_at_ms) >= self.debounce_ms
        {
            self.stable_pressed = raw_pressed;
            return Some(self.stable_pressed);
        }
        None
    }

    pub fn is_pressed(&self) -> bool {
        self.stable_pressed
    }
}

#[cfg(target_os = "linux")]
pub struct LinuxGpioButtons {
    red: rppal::gpio::InputPin,
    green: rppal::gpio::InputPin,
    red_debouncer: ButtonDebouncer,
    green_debouncer: ButtonDebouncer,
}

#[cfg(target_os = "linux")]
impl LinuxGpioButtons {
    pub fn open() -> coucou_core::Result<Self> {
        let gpio = rppal::gpio::Gpio::new()
            .map_err(|e| coucou_core::CoucouError::Storage(format!("GPIO init failed: {e}")))?;
        let red = gpio
            .get(GPIO_RED_BUTTON)
            .map_err(|e| coucou_core::CoucouError::Storage(format!("GPIO 17 failed: {e}")))?
            .into_input_pullup();
        let green = gpio
            .get(GPIO_GREEN_BUTTON)
            .map_err(|e| coucou_core::CoucouError::Storage(format!("GPIO 27 failed: {e}")))?
            .into_input_pullup();
        Ok(Self {
            red,
            green,
            red_debouncer: ButtonDebouncer::new(DEFAULT_DEBOUNCE_MS),
            green_debouncer: ButtonDebouncer::new(DEFAULT_DEBOUNCE_MS),
        })
    }

    /// Polls both active-low buttons and returns `(red_edge, green_edge)`.
    pub fn poll(&mut self, now_ms: u64) -> (Option<bool>, Option<bool>) {
        let red_raw = self.red.is_low();
        let green_raw = self.green.is_low();
        (
            self.red_debouncer.update(red_raw, now_ms),
            self.green_debouncer.update(green_raw, now_ms),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debouncer_filters_contact_bounce_under_30ms() {
        let mut db = ButtonDebouncer::new(30);
        assert_eq!(db.update(true, 100), None);
        assert_eq!(db.update(false, 110), None); // bounce!
        assert_eq!(db.update(true, 115), None);
        assert_eq!(db.update(true, 130), None); // only 15ms since 115
        assert_eq!(db.update(true, 145), Some(true)); // 30ms stable!
        assert!(db.is_pressed());
        assert_eq!(db.update(false, 200), None);
        assert_eq!(db.update(false, 235), Some(false));
        assert!(!db.is_pressed());
    }
}
