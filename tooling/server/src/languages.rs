const NAMES: [(&str, &str, &str); 37] = [
    ("en", "English", "English"),
    ("de", "German", "Deutsch"),
    ("fr", "French", "Français"),
    ("es", "Spanish", "Español"),
    ("et", "Estonian", "Eesti"),
    ("sv", "Swedish", "Svenska"),
    ("pl", "Polish", "Polski"),
    ("cs", "Czech", "Čeština"),
    ("ko", "Korean", "한국어"),
    ("fi", "Finnish", "Suomi"),
    ("ja", "Japanese", "日本語"),
    ("lv", "Latvian", "Latviešu"),
    ("lt", "Lithuanian", "Lietuvių"),
    ("it", "Italian", "Italiano"),
    ("nl", "Dutch", "Nederlands"),
    ("pt", "Portuguese", "Português"),
    ("ru", "Russian", "Русский"),
    ("zh", "Chinese", "中文"),
    ("da", "Danish", "Dansk"),
    ("no", "Norwegian", "Norsk"),
    ("hu", "Hungarian", "Magyar"),
    ("uk", "Ukrainian", "Українська"),
    ("bg", "Bulgarian", "Български"),
    ("sr", "Serbian", "Српски"),
    ("tr", "Turkish", "Türkçe"),
    ("ro", "Romanian", "Română"),
    ("hr", "Croatian", "Hrvatski"),
    ("ca", "Catalan", "Català"),
    ("el", "Greek", "Ελληνικά"),
    ("ar", "Arabic", "العربية"),
    ("he", "Hebrew", "עברית"),
    ("hi", "Hindi", "हिन्दी"),
    ("te", "Telugu", "తెలుగు"),
    ("ta", "Tamil", "தமிழ்"),
    ("kn", "Kannada", "ಕನ್ನಡ"),
    ("ml", "Malayalam", "മലയാളം"),
    ("bn", "Bengali", "বাংলা"),
];

pub fn english_name(code: &str) -> &'static str {
    NAMES.iter().find(|(known, _, _)| *known == code).map_or("Other", |found| found.1)
}

pub fn native_name(code: &str) -> &'static str {
    NAMES.iter().find(|(known, _, _)| *known == code).map_or("Other", |found| found.2)
}
