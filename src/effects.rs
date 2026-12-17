//! Effect strengths in percent. A negative value remembers the strength
//! while the switch is off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Effect {
    Stretch,
    Bounce,
    Hover,
    Morph,
    Ripple,
    Light,
}

use Effect::*;

pub const ALL: [Effect; 6] = [Stretch, Bounce, Hover, Morph, Ripple, Light];

impl Effect {
    pub fn label(self) -> &'static str {
        match self {
            Stretch => "Растяжение островка",
            Bounce => "Упругость при отпускании",
            Hover => "Расширение при наведении",
            Morph => "Анимация раскрытия",
            Ripple => "Волны по краю экрана",
            Light => "Подсветка рамки и островка",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Stretch => "stretch",
            Bounce => "bounce",
            Hover => "hover",
            Morph => "morph",
            Ripple => "ripple",
            Light => "light",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Effects([i16; ALL.len()]);

impl Default for Effects {
    fn default() -> Self {
        Self([100; ALL.len()])
    }
}

impl Effects {
    pub fn strength(self, effect: Effect) -> f64 {
        self.0[effect as usize].max(0) as f64 / 100.0
    }

    pub fn percent(self, effect: Effect) -> i16 {
        self.0[effect as usize].abs()
    }

    pub fn toggle(&mut self, effect: Effect) {
        self.0[effect as usize] *= -1;
    }

    pub fn set(&mut self, effect: Effect, percent: i16) {
        self.0[effect as usize] = if percent <= 0 {
            -self.percent(effect)
        } else {
            percent.min(100)
        };
    }

    pub fn describe(self) -> String {
        ALL.map(|e| format!("{}:{}", e.key(), self.0[e as usize])).join(",")
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        let mut effects = Self::default();
        for entry in value.split(',') {
            let error = || format!("invalid effect {entry:?}");
            let (name, level) = entry.trim().split_once(':').ok_or_else(error)?;
            let effect = ALL.into_iter().find(|e| e.key() == name).ok_or_else(error)?;
            let level = level.parse::<i16>().map_err(|_| error())?;
            if !(-100..=100).contains(&level) {
                return Err(error());
            }
            effects.0[effect as usize] = if level == 0 { -100 } else { level };
        }
        Ok(effects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_strength_survives_reload() {
        let mut effects = Effects::parse("stretch:45,light:0").unwrap();
        effects.toggle(Stretch);
        let mut saved = Effects::parse(&effects.describe()).unwrap();
        assert_eq!(saved.strength(Stretch), 0.0);
        assert_eq!(saved.strength(Light), 0.0);
        saved.toggle(Stretch);
        assert_eq!(saved.strength(Stretch), 0.45);
        assert!(Effects::parse("stretch:101").is_err());
    }
}
