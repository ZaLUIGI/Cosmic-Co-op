//! What our menu takes the place of on the title.

use sb4_assets::archive::Archive;

use crate::patch::{hide_pane, layout_panes};

/// Hides the "Press (A) and (B)." line in `LayoutData/PressStart.arc`.
pub fn hide(archive: &mut Archive) -> Result<(), String> {
    hide_in(archive, "blyt/PressStart.brlyt", "PressStart")
}

/// Hides the game's name under the logo in `LayoutData/TitleLogo.arc`: Japan's and Asia's versions show it.
pub fn hide_name(archive: &mut Archive) -> Result<(), String> {
    hide_in(archive, "blyt/TitleLogo.brlyt", "SubLogo")
}

fn hide_in(archive: &mut Archive, layout: &str, pane: &str) -> Result<(), String> {
    let unknown = || format!("{layout} does not have {pane}");
    let file = archive.find_suffix(layout).ok_or_else(unknown)?.clone();
    let layout = archive.bytes_mut(&file);
    let (_, at) = layout_panes(layout).into_iter().find(|(name, _)| name == pane).ok_or_else(unknown)?;
    hide_pane(layout, at);
    Ok(())
}
