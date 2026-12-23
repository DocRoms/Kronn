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
         Pour chaque écran modifié sous `frontend/` (composants, CSS, textes visibles), prévoyez \
         les captures avant (branche cible) / après (votre HEAD), en clair et en sombre selon \
         `docs/conventions/pull-requests.md`. Avec la CI UI captures, ajoutez le bloc `ui-captures` \
         au `summary` et au message de commit pour autoCode. Ajoutez les données fictives de tout \
         nouvel état. Sinon, prenez les captures et listez-les dans le `summary` pour publication. \
         Si un écran manque, dites lequel et pourquoi dans `limitations`. Aucun changement d'UI : \
         rien à capturer.\n\n",
        "## UI captures\n\
         For every screen changed under `frontend/` (components, CSS, visible text), provide \
         before (target branch) / after (your HEAD) captures, light and dark, following \
         `docs/conventions/pull-requests.md`. With UI captures CI, include the `ui-captures` block \
         in the `summary` and commit message for autoCode. Add a mock scenario for each new state. \
         Otherwise take the captures and list them in the `summary` for publication. If any screen \
         is missing, say which and why in `limitations`. No UI change: \
         nothing to capture.\n\n",
        "## Capturas de UI\n\
         Para cada pantalla modificada bajo `frontend/` (componentes, CSS, textos visibles), \
         aporta capturas antes (rama de destino) / después (tu HEAD), en claro y en oscuro, \
         según `docs/conventions/pull-requests.md`. Con la CI UI captures, incluye el bloque \
         `ui-captures` en el `summary` y el mensaje del commit para autoCode. Añade datos ficticios \
         para cada estado nuevo. De lo contrario, toma las capturas y enuméralas en el `summary` \
         para su publicación. Si falta alguna pantalla, indica cuál y por qué en `limitations`. \
         Sin cambio de UI: nada que capturar.\n\n",
        "## UI 截图\n\
         如果您的改动影响 `frontend/` 下显示的内容（组件、CSS、屏幕上可见的文字），请按照 \
         `docs/conventions/pull-requests.md` 为每个改动的界面提供改动前（目标分支）/ 改动后（您的 HEAD）\
         的截图，浅色和深色各一套。使用 UI captures CI 时，请在 `summary` 和提交消息中加入 `ui-captures` \
         块供 autoCode 使用，并为每个新状态添加模拟数据。否则请自行截图并在 `summary` 中列出以便发布。\
         如果缺少某个界面的截图，请在 `limitations` 中说明是哪个以及原因。\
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
