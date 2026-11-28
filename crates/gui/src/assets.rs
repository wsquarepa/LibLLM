//! The SVG files the app's icons are drawn from. GPUI draws nothing for an icon whose file the
//! application's asset source cannot load.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

// The icons the toolkit's default bundle leaves out.
gpui_kit_assets::icon_assets!(ExtraIcons, [LibraryBig, SquarePen]);

/// The toolkit's default icons and the extra ones the app draws.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => gpui_kit_assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut listed = ExtraIcons.list(path)?;
        listed.extend(gpui_kit_assets::Assets.list(path)?);
        Ok(listed)
    }
}

#[cfg(test)]
mod tests {
    use gpui::AssetSource as _;
    use gpui_kit_assets::IconName;

    use super::AppAssets;

    #[test]
    fn the_toolkits_icons_and_the_sidebars_own_are_drawn() {
        for icon in [
            IconName::Settings,
            IconName::Close,
            IconName::ArrowLeft,
            IconName::ChevronDown,
            IconName::Search,
            IconName::PanelLeftClose,
            IconName::PanelLeftOpen,
            IconName::LibraryBig,
            IconName::SquarePen,
        ] {
            let path = icon.path();
            let loaded = AppAssets.load(&path).expect("the icon is bundled");
            assert!(loaded.is_some_and(|svg| !svg.is_empty()), "{path}");
        }
    }
}
