//! Sampling parameter labels, concise preset summaries, and parsing for the editor.

use adamantine_core::sampling::SamplingParams;
use thiserror::Error;

/// Slider positions of a fractional parameter are spelled to this many steps per unit, which
/// drops the noise a single-precision position picks up.
const SPELLED_STEPS_PER_UNIT: f64 = 100.0;

/// One sampling parameter, declared in the order an editor lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parameter {
    Temperature,
    TopP,
    TopK,
    MinP,
    RepeatPenalty,
    RepeatLastN,
    MaxTokens,
}

/// The values a parameter's slider covers. A new value must lie within `min..=max`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderRange {
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Number {
    Real(f64),
    Whole(i64),
}

impl Number {
    fn approximate(self) -> f64 {
        match self {
            Self::Real(value) => value,
            Self::Whole(value) => value as f64,
        }
    }
}

enum Slot<'a> {
    Real(&'a mut f64),
    Whole(&'a mut i64),
}

#[derive(Debug, Clone, PartialEq, Error)]
pub enum ParameterError {
    #[error("{label}: {text:?} is not a number")]
    NotANumber { label: &'static str, text: String },
    #[error("{label}: {text:?} is not a whole number")]
    NotAWholeNumber { label: &'static str, text: String },
    #[error("{label}: {value} is outside {min} to {max}")]
    OutOfRange {
        label: &'static str,
        value: String,
        min: f32,
        max: f32,
    },
}

impl Parameter {
    pub const COUNT: usize = 7;

    pub const ALL: [Parameter; Self::COUNT] = [
        Self::Temperature,
        Self::TopP,
        Self::TopK,
        Self::MinP,
        Self::RepeatPenalty,
        Self::RepeatLastN,
        Self::MaxTokens,
    ];

    /// The parameter's position in [`Parameter::ALL`].
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Temperature => "Temperature",
            Self::TopP => "Top P",
            Self::TopK => "Top K",
            Self::MinP => "Min P",
            Self::RepeatPenalty => "Repeat penalty",
            Self::RepeatLastN => "Repeat window (tokens)",
            Self::MaxTokens => "Max tokens (-1 for unlimited)",
        }
    }

    pub fn slider(self) -> SliderRange {
        let (min, max, step) = match self {
            Self::Temperature => (0.0, 2.0, 0.05),
            Self::TopP | Self::MinP => (0.0, 1.0, 0.01),
            Self::TopK => (1.0, 100.0, 1.0),
            Self::RepeatPenalty => (0.0, 2.0, 0.01),
            Self::RepeatLastN | Self::MaxTokens => (-1.0, 32767.0, 1.0),
        };
        SliderRange { min, max, step }
    }

    fn number(self, params: &SamplingParams) -> Number {
        match self {
            Self::Temperature => Number::Real(params.temperature),
            Self::TopP => Number::Real(params.top_p),
            Self::TopK => Number::Whole(params.top_k),
            Self::MinP => Number::Real(params.min_p),
            Self::RepeatPenalty => Number::Real(params.repeat_penalty),
            Self::RepeatLastN => Number::Whole(params.repeat_last_n),
            Self::MaxTokens => Number::Whole(params.max_tokens),
        }
    }

    fn slot(self, params: &mut SamplingParams) -> Slot<'_> {
        match self {
            Self::Temperature => Slot::Real(&mut params.temperature),
            Self::TopP => Slot::Real(&mut params.top_p),
            Self::TopK => Slot::Whole(&mut params.top_k),
            Self::MinP => Slot::Real(&mut params.min_p),
            Self::RepeatPenalty => Slot::Real(&mut params.repeat_penalty),
            Self::RepeatLastN => Slot::Whole(&mut params.repeat_last_n),
            Self::MaxTokens => Slot::Whole(&mut params.max_tokens),
        }
    }

    /// The text a number box shows for the parameter's value in `params`.
    pub fn shown(self, params: &SamplingParams) -> String {
        match self.number(params) {
            Number::Real(value) => value.to_string(),
            Number::Whole(value) => value.to_string(),
        }
    }

    /// Where a slider stands for the parameter's value in `params`.
    pub fn slider_position(self, params: &SamplingParams) -> f32 {
        self.number(params).approximate() as f32
    }

    /// The text for a slider moved to `position`.
    pub fn slider_text(self, position: f32) -> String {
        match self.number(&SamplingParams::default()) {
            Number::Real(_) => {
                let spelled = (f64::from(position) * SPELLED_STEPS_PER_UNIT).round();
                (spelled / SPELLED_STEPS_PER_UNIT).to_string()
            }
            Number::Whole(_) => (position.round() as i64).to_string(),
        }
    }

    /// Reads `text` into the parameter's field of `params`, without checking its range.
    fn parse(self, text: &str, params: &mut SamplingParams) -> Result<(), ParameterError> {
        let text = text.trim();
        let label = self.label();
        match self.slot(params) {
            Slot::Real(field) => {
                *field = text.parse().map_err(|_| ParameterError::NotANumber {
                    label,
                    text: text.to_owned(),
                })?;
            }
            Slot::Whole(field) => {
                *field = text.parse().map_err(|_| ParameterError::NotAWholeNumber {
                    label,
                    text: text.to_owned(),
                })?;
            }
        }
        Ok(())
    }

    fn check_range(self, params: &SamplingParams) -> Result<(), ParameterError> {
        let SliderRange { min, max, .. } = self.slider();
        let value = self.number(params).approximate();
        // NaN lies in no range, so it is refused too.
        if (f64::from(min)..=f64::from(max)).contains(&value) {
            Ok(())
        } else {
            Err(ParameterError::OutOfRange {
                label: self.label(),
                value: self.shown(params),
                min,
                max,
            })
        }
    }
}

fn parse_all(
    original: &SamplingParams,
    texts: &[String; Parameter::COUNT],
) -> Result<SamplingParams, ParameterError> {
    let mut parsed = original.clone();
    for (parameter, text) in Parameter::ALL.into_iter().zip(texts) {
        parameter.parse(text, &mut parsed)?;
    }
    Ok(parsed)
}

/// The parameters spelled by `texts`, one per [`Parameter::ALL`] entry. Only a value that
/// differs from `original` is held to its range, so a stored value from outside it (an imported
/// one) survives an edit of the others. Returns the first problem in parameter order for text
/// that is not a number of the parameter's kind, and then for a changed value out of range.
pub fn read_parameters(
    original: &SamplingParams,
    texts: &[String; Parameter::COUNT],
) -> Result<SamplingParams, ParameterError> {
    let parsed = parse_all(original, texts)?;
    for parameter in Parameter::ALL {
        if parameter.number(&parsed) != parameter.number(original) {
            parameter.check_range(&parsed)?;
        }
    }
    Ok(parsed)
}

/// Whether `texts` spell anything other than `original`. Unreadable text counts as a change.
pub fn parameters_changed(original: &SamplingParams, texts: &[String; Parameter::COUNT]) -> bool {
    parse_all(original, texts).map_or(true, |parsed| parsed != *original)
}

/// How many of the parameters that filter tokens a summary has room for beside the temperature.
const SUMMARY_FILTERS: usize = 2;

/// Min P lets every token through at this value.
const MIN_P_OFF: f64 = 0.;
/// Top P lets every token through at this value.
const TOP_P_OFF: f64 = 1.;

/// One line naming the temperature and up to two enabled filters in Min P, Top P, Top K order. A
/// filter is off at the value that lets every token through.
///
/// Values show two decimals. A filter that is on but would show its off value in two decimals
/// (Min P 0.004 as `0.00`, Top P 0.996 as `1.00`) shows three, and one that would still show
/// its off value in three shows the nearest three-decimal value on its side of off (Min P 0.0001
/// as `0.001`), so a filter that is on never reads as off.
pub fn summary(params: &SamplingParams) -> String {
    let filters = [
        (params.min_p > MIN_P_OFF).then(|| {
            format!(
                "{} {}",
                Parameter::MinP.label(),
                filter_value(params.min_p, MIN_P_OFF)
            )
        }),
        (params.top_p < TOP_P_OFF).then(|| {
            format!(
                "{} {}",
                Parameter::TopP.label(),
                filter_value(params.top_p, TOP_P_OFF)
            )
        }),
        (params.top_k > 0).then(|| format!("{} {}", Parameter::TopK.label(), params.top_k)),
    ];
    std::iter::once(format!("Temp {:.2}", params.temperature))
        .chain(filters.into_iter().flatten().take(SUMMARY_FILTERS))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `value`, a filter that is on, in the decimals [`summary`] gives it so it never reads as `off`.
fn filter_value(value: f64, off: f64) -> String {
    let two = format!("{value:.2}");
    if two != format!("{off:.2}") {
        return two;
    }
    let three = format!("{value:.3}");
    if three != format!("{off:.3}") {
        return three;
    }
    let step = if value > off { 0.001 } else { -0.001 };
    format!("{:.3}", off + step)
}

#[cfg(test)]
mod tests {
    use adamantine_core::sampling::SamplingParams;

    use super::*;

    fn texts(params: &SamplingParams) -> [String; Parameter::COUNT] {
        Parameter::ALL.map(|parameter| parameter.shown(params))
    }

    fn with(
        params: &SamplingParams,
        parameter: Parameter,
        text: &str,
    ) -> [String; Parameter::COUNT] {
        let mut texts = texts(params);
        texts[parameter.index()] = text.to_owned();
        texts
    }

    #[test]
    fn untouched_text_reads_back_as_the_original_parameters() {
        let original = SamplingParams::default();

        assert_eq!(
            read_parameters(&original, &texts(&original)),
            Ok(original.clone())
        );
        assert!(!parameters_changed(&original, &texts(&original)));
    }

    #[test]
    fn text_that_spells_the_same_number_is_no_change() {
        let original = SamplingParams::default();
        let spelled = with(&original, Parameter::Temperature, " 0.80 ");

        assert!(!parameters_changed(&original, &spelled));
        assert_eq!(read_parameters(&original, &spelled), Ok(original));
    }

    #[test]
    fn a_new_value_is_read_into_its_own_parameter() {
        let original = SamplingParams::default();
        let typed = with(&original, Parameter::MaxTokens, "512");

        assert!(parameters_changed(&original, &typed));
        assert_eq!(
            read_parameters(&original, &typed),
            Ok(SamplingParams {
                max_tokens: 512,
                ..original
            })
        );
    }

    #[test]
    fn text_that_is_not_a_number_of_the_right_kind_is_refused() {
        let original = SamplingParams::default();
        for (parameter, text, message) in [
            (Parameter::TopP, "lots", "Top P: \"lots\" is not a number"),
            (
                Parameter::TopK,
                "1.5",
                "Top K: \"1.5\" is not a whole number",
            ),
            (Parameter::MinP, "", "Min P: \"\" is not a number"),
        ] {
            let typed = with(&original, parameter, text);

            assert!(parameters_changed(&original, &typed), "{text:?}");
            let error = read_parameters(&original, &typed).unwrap_err();
            assert_eq!(error.to_string(), message);
        }
    }

    #[test]
    fn a_changed_value_outside_its_range_is_refused() {
        let original = SamplingParams::default();
        for (parameter, text) in [
            (Parameter::Temperature, "2.5"),
            (Parameter::Temperature, "NaN"),
            (Parameter::TopK, "0"),
            (Parameter::RepeatLastN, "-2"),
        ] {
            let error = read_parameters(&original, &with(&original, parameter, text)).unwrap_err();

            assert!(
                matches!(error, ParameterError::OutOfRange { .. }),
                "{text}: {error}"
            );
        }
    }

    #[test]
    fn a_stored_value_outside_its_range_is_kept_while_it_is_untouched() {
        let original = SamplingParams {
            top_k: 0,
            temperature: 3.5,
            ..SamplingParams::default()
        };
        let typed = with(&original, Parameter::MaxTokens, "64");

        let read = read_parameters(&original, &typed).unwrap();

        assert_eq!(
            (read.top_k, read.temperature, read.max_tokens),
            (0, 3.5, 64)
        );
    }

    #[test]
    fn a_slider_position_is_spelled_without_float_noise() {
        assert_eq!(Parameter::Temperature.slider_text(0.85_f32), "0.85");
        assert_eq!(Parameter::TopP.slider_text(0.07_f32), "0.07");
        assert_eq!(Parameter::TopK.slider_text(41.0_f32), "41");
        assert_eq!(Parameter::MaxTokens.slider_text(-1.0_f32), "-1");
    }

    fn params(temperature: f64, min_p: f64, top_p: f64, top_k: i64) -> SamplingParams {
        SamplingParams {
            temperature,
            min_p,
            top_p,
            top_k,
            ..SamplingParams::default()
        }
    }

    #[test]
    fn the_summary_names_temperature_and_up_to_two_filters_that_are_on() {
        for (params, expected) in [
            (
                params(1.1, 0.05, 1.0, 40),
                "Temp 1.10, Min P 0.05, Top K 40",
            ),
            (
                SamplingParams::default(),
                "Temp 0.80, Min P 0.05, Top P 0.95",
            ),
            (params(0.3, 0.0, 0.9, 0), "Temp 0.30, Top P 0.90"),
            (params(1.4, 0.1, 1.0, -1), "Temp 1.40, Min P 0.10"),
            (params(0.0, 0.0, 1.0, 0), "Temp 0.00"),
        ] {
            assert_eq!(summary(&params), expected);
        }
    }

    #[test]
    fn a_filter_that_is_on_never_shows_its_off_value() {
        for (params, expected) in [
            (params(0.8, 0.004, 1.0, 0), "Temp 0.80, Min P 0.004"),
            (params(0.8, 0.0001, 1.0, 0), "Temp 0.80, Min P 0.001"),
            (params(0.8, 0.0, 0.996, 0), "Temp 0.80, Top P 0.996"),
            (params(0.8, 0.0, 0.9999, 0), "Temp 0.80, Top P 0.999"),
            (
                params(0.8, 0.006, 0.994, 0),
                "Temp 0.80, Min P 0.01, Top P 0.99",
            ),
        ] {
            assert_eq!(summary(&params), expected);
        }
    }
}
