//! Language codes. Providers take two-letter codes (ISO 639-1) as a hint but
//! name the language they heard in their own way: `en`, `eng` (ElevenLabs
//! Scribe) or `english` (Whisper). A meeting keeps that language and sends it
//! as the hint the next time, so it has to be a code every provider accepts.

/// ISO 639-1 code, ISO 639-3 code, English name.
const LANGUAGES: &[(&str, &str, &str)] = &[
    ("af", "afr", "afrikaans"),
    ("am", "amh", "amharic"),
    ("ar", "ara", "arabic"),
    ("as", "asm", "assamese"),
    ("az", "aze", "azerbaijani"),
    ("be", "bel", "belarusian"),
    ("bg", "bul", "bulgarian"),
    ("bn", "ben", "bengali"),
    ("bs", "bos", "bosnian"),
    ("ca", "cat", "catalan"),
    ("cs", "ces", "czech"),
    ("cy", "cym", "welsh"),
    ("da", "dan", "danish"),
    ("de", "deu", "german"),
    ("el", "ell", "greek"),
    ("en", "eng", "english"),
    ("es", "spa", "spanish"),
    ("et", "est", "estonian"),
    ("fa", "fas", "persian"),
    ("ff", "ful", "fulah"),
    ("fi", "fin", "finnish"),
    ("fr", "fra", "french"),
    ("ga", "gle", "irish"),
    ("gl", "glg", "galician"),
    ("gu", "guj", "gujarati"),
    ("ha", "hau", "hausa"),
    ("he", "heb", "hebrew"),
    ("hi", "hin", "hindi"),
    ("hr", "hrv", "croatian"),
    ("hu", "hun", "hungarian"),
    ("hy", "hye", "armenian"),
    ("id", "ind", "indonesian"),
    ("ig", "ibo", "igbo"),
    ("is", "isl", "icelandic"),
    ("it", "ita", "italian"),
    ("ja", "jpn", "japanese"),
    ("jv", "jav", "javanese"),
    ("ka", "kat", "georgian"),
    ("kk", "kaz", "kazakh"),
    ("km", "khm", "khmer"),
    ("kn", "kan", "kannada"),
    ("ko", "kor", "korean"),
    ("ku", "kur", "kurdish"),
    ("ky", "kir", "kyrgyz"),
    ("lb", "ltz", "luxembourgish"),
    ("lg", "lug", "ganda"),
    ("ln", "lin", "lingala"),
    ("lo", "lao", "lao"),
    ("lt", "lit", "lithuanian"),
    ("lv", "lav", "latvian"),
    ("mi", "mri", "maori"),
    ("mk", "mkd", "macedonian"),
    ("ml", "mal", "malayalam"),
    ("mn", "mon", "mongolian"),
    ("mr", "mar", "marathi"),
    ("ms", "msa", "malay"),
    ("mt", "mlt", "maltese"),
    ("my", "mya", "burmese"),
    ("ne", "nep", "nepali"),
    ("nl", "nld", "dutch"),
    ("no", "nor", "norwegian"),
    ("ny", "nya", "chichewa"),
    ("oc", "oci", "occitan"),
    ("or", "ori", "odia"),
    ("pa", "pan", "punjabi"),
    ("pl", "pol", "polish"),
    ("ps", "pus", "pashto"),
    ("pt", "por", "portuguese"),
    ("ro", "ron", "romanian"),
    ("ru", "rus", "russian"),
    ("sd", "snd", "sindhi"),
    ("sk", "slk", "slovak"),
    ("sl", "slv", "slovenian"),
    ("sn", "sna", "shona"),
    ("so", "som", "somali"),
    ("sr", "srp", "serbian"),
    ("sv", "swe", "swedish"),
    ("sw", "swa", "swahili"),
    ("ta", "tam", "tamil"),
    ("te", "tel", "telugu"),
    ("tg", "tgk", "tajik"),
    ("th", "tha", "thai"),
    ("tl", "fil", "tagalog"),
    ("tr", "tur", "turkish"),
    ("uk", "ukr", "ukrainian"),
    ("ur", "urd", "urdu"),
    ("uz", "uzb", "uzbek"),
    ("vi", "vie", "vietnamese"),
    ("wo", "wol", "wolof"),
    ("xh", "xho", "xhosa"),
    ("zh", "zho", "chinese"),
    ("zh", "cmn", "mandarin"),
    ("zu", "zul", "zulu"),
];

/// The language as a code that can be sent as a hint: `en` and `pt-BR` stay,
/// `eng` and `English` become `en`. `None` for anything else, so that the
/// provider detects the language instead of turning the request down.
pub fn hint(language: &str) -> Option<String> {
    let language = language.trim();
    let base = language.split(['-', '_']).next().unwrap_or(language);
    if base.len() == 2 && base.chars().all(|c| c.is_ascii_alphabetic()) {
        return Some(language.to_string());
    }
    let base = base.to_lowercase();
    LANGUAGES
        .iter()
        .find(|(_, code, name)| *code == base || *name == base)
        .map(|(short, _, _)| short.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spelling_becomes_a_code_providers_accept() {
        for (given, expected) in [
            ("en", "en"),
            ("pt-BR", "pt-BR"),
            ("eng", "en"),
            ("rus", "ru"),
            ("cmn", "zh"),
            ("english", "en"),
            ("Russian", "ru"),
            (" deu ", "de"),
        ] {
            assert_eq!(hint(given).as_deref(), Some(expected), "{given}");
        }
    }

    #[test]
    fn unknown_languages_are_left_to_the_provider() {
        for given in ["", "auto", "yue", "??", "klingon"] {
            assert_eq!(hint(given), None, "{given}");
        }
    }
}
