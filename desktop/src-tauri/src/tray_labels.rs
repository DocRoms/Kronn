//! Tray menu strings, one row per UI language the frontend ships.

/// The two entries of the tray menu, in one language.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct TrayLabels {
    pub open: &'static str,
    pub quit: &'static str,
}

const EN: TrayLabels = TrayLabels {
    open: "Open Kronn",
    quit: "Quit",
};
const FR: TrayLabels = TrayLabels {
    open: "Ouvrir Kronn",
    quit: "Quitter",
};
const ES: TrayLabels = TrayLabels {
    open: "Abrir Kronn",
    quit: "Salir",
};
const ZH: TrayLabels = TrayLabels {
    open: "打开 Kronn",
    quit: "退出",
};

/// Labels for a UI language code (`fr`, `en-US`, `zh_CN`...); English for anything else.
pub fn labels_for(language: &str) -> TrayLabels {
    let base = language
        .trim()
        .split(['-', '_', '.'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match base.as_str() {
        "fr" => FR,
        "es" => ES,
        "zh" => ZH,
        _ => EN,
    }
}

/// Language of the system, read from the usual locale variables, until the frontend speaks.
pub fn system_language() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| kronn::core::child_env::var(name).ok())
        .find(|value| !value.is_empty() && value != "C" && value != "POSIX")
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_ui_language_has_its_own_labels() {
        assert_eq!(labels_for("en").open, "Open Kronn");
        assert_eq!(labels_for("fr").open, "Ouvrir Kronn");
        assert_eq!(labels_for("fr").quit, "Quitter");
        assert_eq!(labels_for("es").quit, "Salir");
        assert_eq!(labels_for("zh").quit, "退出");
        let all = [
            labels_for("en"),
            labels_for("fr"),
            labels_for("es"),
            labels_for("zh"),
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.open, b.open);
                assert_ne!(a.quit, b.quit);
            }
        }
    }

    #[test]
    fn region_and_encoding_suffixes_are_ignored() {
        assert_eq!(labels_for("fr_FR.UTF-8"), labels_for("fr"));
        assert_eq!(labels_for("zh-CN"), labels_for("zh"));
        assert_eq!(labels_for("ES"), labels_for("es"));
    }

    #[test]
    fn an_unknown_language_falls_back_to_english() {
        assert_eq!(labels_for("de"), labels_for("en"));
        assert_eq!(labels_for(""), labels_for("en"));
    }
}
