macro_rules! messages {
    ($($id:ident: $en:literal;)*) => {
        #[derive(Debug, Clone, Copy, Eq, PartialEq)]
        pub enum Message { $($id),* }
        impl Message {
            #[cfg(test)]
            const ALL: &'static [Self] = &[$(Self::$id),*];

            pub fn text(self) -> &'static str {
                match self { $(Self::$id => $en),* }
            }
        }
    }
}

messages! {
    Channels: "Subtitles";
    Style: "Appearance";
    Dispatch: "Police";
    Advanced: "Advanced";
    Keys: "Controls";
    Toggle: "Show Subtitles";
    Music: "Song Lyrics";
    Radio: "Car Radio";
    Npc: "Pedestrians";
    Police: "Police Dispatch";
    On: "On";
    Off: "Off";
    Font: "Subtitle Size";
    Small: "Small";
    Medium: "Medium";
    Large: "Large";
    Scale: "HUD Scale";
    FollowSize: "Match Native Size";
    NpcScale: "Pedestrian Scale";
    NpcStyle: "Pedestrian Style";
    NpcStyleOffset: "Offset Callout";
    NpcStyleMist: "Ink Mist";
    NpcStylePill: "Frosted Pill";
    NpcStyleLight: "Light Bubble";
    NpcStyleAccent: "Left Accent Tag";
    NpcStyleStrip: "Bottom-Line Strip";
    NpcStyleNative: "Native Game Bar";
    NpcStyleSand: "Warm Sand Pill";
    NpcBackdrop: "Backdrop Opacity";
    NpcBlockedOpacity: "Blocked Visibility";
    Outline: "Text Outline";
    Opacity: "Overall Opacity";
    Distance: "Speaker Distance";
    Count: "Max Speakers";
    Lines: "Lyric Lines";
    SongInfo: "Song & Artist";
    Caption: "Dispatch Captions";
    Trigger: "Caption Trigger";
    Automatic: "Auto";
    WantedOnly: "When Wanted";
    Always: "Always";
    Board: "Tactical Board";
    Banner: "Event Banner";
    KeepIntel: "Keep Until Clear";
    Anchor: "Board Position";
    TopLeft: "Top Left";
    TopRight: "Top Right";
    BottomLeft: "Bottom Left";
    BottomRight: "Bottom Right";
    AboveMinimap: "Above Minimap";
    BelowWanted: "Below Wanted Stars";
    EventTime: "Banner Duration";
    IntelTime: "Intel Lifetime";
    Backend: "Renderer";
    Dcomp: "DirectComposition";
    SingleSwapchain: "Single Surface";
    Layered: "Layered Window";
    Device: "Graphics Device";
    Warp: "CPU (WARP)";
    Hardware: "GPU (Hardware)";
    HideUnfocused: "Hide Unfocused";
    Sight: "Require Line of Sight";
    FadeDistance: "Fade Start Distance";
    RequireAlt: "Require Alt";
    Probe: "Diagnostic Log";
    History: "Dialogue History";
    HistorySide: "History Side";
    HistorySave: "Save History Log";
    SideRight: "Right";
    SideLeft: "Left";
    Panel: "Open Settings";
    Preview: "Layout Preview";
    Dump: "Write Diagnostics";
    Reload: "Reload Files";
    Reset: "Reset Defaults";
    ConfirmReset: "Press again to reset";
    Capture: "Press a key";
    Conflict: "Key unavailable";
    SaveError: "Save failed";
    Saved: "Saved";
    Loaded: "Defaults restored";
    Back: "Back";
    Cancel: "Cancel";
    Clear: "Clear";
    Move: "Select";
    Change: "Change";
    Assign: "Set";
    Page: "Tab";
    Close: "Close";
    ToggleHint: "Toggle";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_messages_are_non_empty_english() {
        for &key in Message::ALL {
            let text = key.text();
            assert!(!text.is_empty(), "{key:?}");
            assert!(text.is_ascii(), "{key:?}: {text:?}");
        }
    }
}
