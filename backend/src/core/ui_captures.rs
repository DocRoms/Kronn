//! KT-1682 — what a worker brief and a review hand-back say about the
//! before / after captures a UI-changing PR carries. The rule itself lives in
//! `docs/conventions/pull-requests.md`; these are the two places an agent is
//! told it, in the language of the room.

use crate::core::room_lang::RoomLang;

/// The brief section: a worker that changes what renders under `frontend/`
/// takes the captures and hands them over, or says why it could not. A lane
/// cannot push, so the principal publishes them.
pub fn brief_section(lang: RoomLang) -> &'static str {
    lang.pick(
        "## Captures d'UI\n\
         Si votre changement modifie ce qui s'affiche sous `frontend/` (composants, CSS, textes \
         visibles à l'écran), prenez des captures avant (branche cible) / après (votre HEAD) de \
         chaque écran modifié, en clair et en sombre, comme le décrit \
         `docs/conventions/pull-requests.md`, et nommez-les (écran, thème, chemin) dans le \
         `summary` de votre livraison pour que le principal les publie sur la PR. Si vous ne pouvez pas \
         capturer un écran, dites lequel et pourquoi dans `limitations`. Aucun changement d'UI : \
         rien à capturer.\n\n",
        "## UI captures\n\
         If your change alters what renders under `frontend/` (components, CSS, strings shown \
         on screen), take before (target branch) / after (your HEAD) captures of each changed \
         screen, light and dark, as `docs/conventions/pull-requests.md` describes, and name them \
         (screen, theme, path) in your delivery `summary` so the principal publishes them on the \
         PR. If you cannot capture a screen, say which and why in `limitations`. No UI change: \
         nothing to capture.\n\n",
        "## Capturas de UI\n\
         Si tu cambio modifica lo que se muestra bajo `frontend/` (componentes, CSS, textos \
         visibles en pantalla), toma capturas antes (rama de destino) / después (tu HEAD) de cada \
         pantalla modificada, en claro y en oscuro, como describe \
         `docs/conventions/pull-requests.md`, y nómbralas (pantalla, tema, ruta) en el `summary` \
         de tu entrega para que el principal las publique en la PR. Si no puedes capturar una \
         pantalla, di cuál y por qué en `limitations`. Sin cambio de UI: nada que capturar.\n\n",
        "## UI 截图\n\
         如果您的改动影响 `frontend/` 下显示的内容（组件、CSS、屏幕上可见的文字），请为每个改动的界面\
         拍摄改动前（目标分支）/ 改动后（您的 HEAD）的截图，浅色和深色各一套，按 \
         `docs/conventions/pull-requests.md` 所述，并在交付的 `summary` 中列出它们（界面、主题、路径），\
         以便主代理将其发布到 PR 上。如果无法截取某个界面，请在 `limitations` 中说明是哪个以及原因。\
         没有 UI 改动：无需截图。\n\n",
    )
}

/// The tail of a `request_changes` hand-back: a fix that changes an already
/// captured screen retakes its captures from the new head.
pub fn retake_hint(lang: RoomLang) -> &'static str {
    lang.pick(
        "\n\n## Captures d'UI\n\
         Si un correctif modifie un écran de `frontend/` déjà capturé, reprenez les captures \
         concernées depuis le nouveau HEAD et nommez-les dans le `summary` \
         (`docs/conventions/pull-requests.md`).",
        "\n\n## UI captures\n\
         If a fix changes an already captured `frontend/` screen, retake the affected captures \
         from the new HEAD and name them in the `summary` (`docs/conventions/pull-requests.md`).",
        "\n\n## Capturas de UI\n\
         Si una corrección cambia una pantalla de `frontend/` ya capturada, vuelve a tomar las \
         capturas afectadas desde el nuevo HEAD y nómbralas en el `summary` \
         (`docs/conventions/pull-requests.md`).",
        "\n\n## UI 截图\n\
         如果某个修复改动了 `frontend/` 中已截图的界面，请从新的 HEAD 重新拍摄受影响的截图，\
         并在 `summary` 中列出它们（`docs/conventions/pull-requests.md`）。",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_texts_name_the_convention_in_each_language() {
        for lang in [RoomLang::Fr, RoomLang::En, RoomLang::Es, RoomLang::Zh] {
            for text in [brief_section(lang), retake_hint(lang)] {
                assert!(text.contains("docs/conventions/pull-requests.md"), "{text}");
                assert!(text.contains("frontend/"), "{text}");
                assert!(text.contains("summary"), "{text}");
            }
            assert!(brief_section(lang).contains("limitations"));
        }
        assert!(brief_section(RoomLang::En).starts_with("## UI captures\n"));
        assert!(brief_section(RoomLang::Fr).starts_with("## Captures d'UI\n"));
    }
}
