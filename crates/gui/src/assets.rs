//! Embedded icons and typefaces for the desktop app.

use std::borrow::Cow;

use gpui::{App, AssetSource, Result, SharedString};

// The icons the toolkit's default bundle leaves out.
gpui_kit_assets::icon_assets!(
    ExtraIcons,
    [
        Brain,
        Bug,
        CodeXml,
        Download,
        GitBranch,
        GitFork,
        GripVertical,
        Image,
        KeyRound,
        LibraryBig,
        LogOut,
        MessageSquare,
        Paperclip,
        Pencil,
        Regex,
        RotateCcw,
        SkipForward,
        SlidersHorizontal,
        SquarePen,
        StepForward,
        StickyNote,
        TextCursorInput,
        Trash,
        Upload,
        UserRound,
        UserX,
        Users
    ]
);

const NOTO_SANS: [(&str, &[u8]); 5] = [
    (
        "fonts/NotoSans-Regular.ttf",
        include_bytes!("../assets/fonts/NotoSans-Regular.ttf"),
    ),
    (
        "fonts/NotoSans-Italic.ttf",
        include_bytes!("../assets/fonts/NotoSans-Italic.ttf"),
    ),
    (
        "fonts/NotoSans-Medium.ttf",
        include_bytes!("../assets/fonts/NotoSans-Medium.ttf"),
    ),
    (
        "fonts/NotoSans-SemiBold.ttf",
        include_bytes!("../assets/fonts/NotoSans-SemiBold.ttf"),
    ),
    (
        "fonts/NotoSans-Bold.ttf",
        include_bytes!("../assets/fonts/NotoSans-Bold.ttf"),
    ),
];

/// Registers the bundled typeface with GPUI. Returns an error if the platform rejects the fonts.
pub(crate) fn register_fonts(cx: &App) -> Result<()> {
    let fonts = NOTO_SANS
        .iter()
        .map(|&(_, bytes)| Cow::Borrowed(bytes))
        .collect();
    cx.text_system()
        .add_fonts(fonts)
        .map_err(|error| error.context("failed to register the bundled Noto Sans fonts"))
}

/// The toolkit's default icons and the extra icons and fonts the app uses.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(&(_, bytes)) = NOTO_SANS.iter().find(|&&(name, _)| name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        match ExtraIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => gpui_kit_assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut listed = ExtraIcons.list(path)?;
        listed.extend(gpui_kit_assets::Assets.list(path)?);
        listed.extend(
            NOTO_SANS
                .iter()
                .filter(|(name, _)| name.starts_with(path))
                .map(|&(name, _)| SharedString::from(name)),
        );
        Ok(listed)
    }
}

#[cfg(test)]
mod tests {
    use gpui::AssetSource as _;
    use gpui_kit_assets::IconName;

    use super::AppAssets;

    #[test]
    fn the_five_noto_sans_faces_are_loadable_assets() {
        let paths = AppAssets.list("fonts").unwrap();
        assert_eq!(paths.len(), 5);
        for face in ["Regular", "Italic", "Medium", "SemiBold", "Bold"] {
            let path = format!("fonts/NotoSans-{face}.ttf");
            assert!(paths.iter().any(|listed| listed.as_ref() == path), "{path}");
            let bytes = AppAssets.load(&path).unwrap().expect("font is bundled");
            assert!(
                bytes.starts_with(b"\0\x01\0\0"),
                "{path} is a TrueType font"
            );
        }
    }

    #[test]
    fn the_toolkits_icons_and_the_apps_own_are_drawn() {
        for icon in [
            IconName::Settings,
            IconName::Close,
            IconName::Paperclip,
            IconName::FileText,
            IconName::ArrowLeft,
            IconName::ChevronDown,
            IconName::ChevronUp,
            IconName::GripVertical,
            IconName::Brain,
            IconName::Search,
            IconName::PanelLeft,
            IconName::PanelLeftOpen,
            IconName::LibraryBig,
            IconName::Plus,
            IconName::SlidersHorizontal,
            IconName::SquarePen,
            IconName::UserRound,
            IconName::Users,
            IconName::ArrowUp,
            IconName::Check,
            IconName::Copy,
            IconName::Pencil,
            IconName::Image,
            IconName::Trash,
            IconName::TriangleAlert,
            IconName::ArrowRight,
            IconName::BookOpen,
            IconName::Bug,
            IconName::Download,
            IconName::Upload,
            IconName::GitBranch,
            IconName::GitFork,
            IconName::CodeXml,
            IconName::RotateCw,
            IconName::RefreshCw,
            IconName::ChevronLeft,
            IconName::ChevronRight,
            IconName::KeyRound,
            IconName::LogOut,
            IconName::MessageSquare,
            IconName::Regex,
            IconName::RotateCcw,
            IconName::SkipForward,
            IconName::SquareTerminal,
            IconName::StepForward,
            IconName::StickyNote,
            IconName::TextCursorInput,
            IconName::UserX,
        ] {
            let path = icon.path();
            let loaded = AppAssets.load(&path).expect("the icon is bundled");
            assert!(loaded.is_some_and(|svg| !svg.is_empty()), "{path}");
        }
    }
}
