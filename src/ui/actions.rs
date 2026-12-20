use gpui::{App, KeyBinding, actions};

actions!(
    reveal,
    [
        QuitApp,
        OpenSelected,
        RenameSelected,
        QuickLook,
        GoUp,
        GoBack,
        GoForward,
        NewTab,
        CloseTab,
        ReopenTab,
        NextTab,
        PrevTab,
        SelectTab1,
        SelectTab2,
        SelectTab3,
        SelectTab4,
        SelectTab5,
        SelectTab6,
        SelectTab7,
        SelectTab8,
        SelectTab9,
        NewWindow,
        NewFolder,
        FocusFolderSearch,
        FocusGlobalSearch,
        FocusAddressBar,
        ToggleSidebar,
        ToggleBookmarkBar,
        OpenBookmarks,
        ToggleBookmarkCurrent,
        OpenSessions,
        ToggleHidden,
        ToggleViewMode,
        CopyFiles,
        CutFiles,
        PasteFiles,
        MovePasteFiles,
        TrashSelected,
        PermanentDeleteSelected,
        SelectAll,
        MoveUp,
        MoveDown,
        ExtendUp,
        ExtendDown,
        EscapeAction,
        PinSearchAsTab,
        // TextInput 编辑快捷键
        InputBackspace,
        InputDelete,
        InputLeft,
        InputRight,
        InputSelectLeft,
        InputSelectRight,
        InputHome,
        InputEnd,
        InputSelectAll,
        InputCopy,
        InputCut,
        InputPaste,
        InputSubmit,
        InputSubmitCmd,
        InputEscape,
    ]
);

pub fn register_keybindings(cx: &mut App) {
    cx.bind_keys(keybindings());
}

fn keybindings() -> Vec<KeyBinding> {
    vec![
        // TextInput 上下文快捷键
        KeyBinding::new("backspace", InputBackspace, Some("TextInput")),
        KeyBinding::new("delete", InputDelete, Some("TextInput")),
        KeyBinding::new("left", InputLeft, Some("TextInput")),
        KeyBinding::new("right", InputRight, Some("TextInput")),
        KeyBinding::new("shift-left", InputSelectLeft, Some("TextInput")),
        KeyBinding::new("shift-right", InputSelectRight, Some("TextInput")),
        KeyBinding::new("home", InputHome, Some("TextInput")),
        KeyBinding::new("end", InputEnd, Some("TextInput")),
        KeyBinding::new("cmd-left", InputHome, Some("TextInput")),
        KeyBinding::new("cmd-right", InputEnd, Some("TextInput")),
        KeyBinding::new("cmd-a", InputSelectAll, Some("TextInput")),
        KeyBinding::new("cmd-c", InputCopy, Some("TextInput")),
        KeyBinding::new("cmd-x", InputCut, Some("TextInput")),
        KeyBinding::new("cmd-v", InputPaste, Some("TextInput")),
        KeyBinding::new("enter", InputSubmit, Some("TextInput")),
        KeyBinding::new("cmd-enter", InputSubmitCmd, Some("TextInput")),
        KeyBinding::new("escape", InputEscape, Some("TextInput")),
        // 主文件浏览区快捷键（仅在非输入框聚焦时生效，避免拦截空格与 ⌘⌫ 等文本输入）
        KeyBinding::new("enter", OpenSelected, Some("Workspace && !TextInput")),
        KeyBinding::new("f2", RenameSelected, Some("Workspace && !TextInput")),
        KeyBinding::new(
            "shift-enter",
            RenameSelected,
            Some("Workspace && !TextInput"),
        ),
        KeyBinding::new("space", QuickLook, Some("Workspace && !TextInput")),
        KeyBinding::new("backspace", GoUp, Some("Workspace && !TextInput")),
        KeyBinding::new("cmd-[", GoBack, Some("Workspace && !TextInput")),
        KeyBinding::new("cmd-]", GoForward, Some("Workspace && !TextInput")),
        KeyBinding::new("up", MoveUp, Some("Workspace && !TextInput")),
        KeyBinding::new("down", MoveDown, Some("Workspace && !TextInput")),
        KeyBinding::new("shift-up", ExtendUp, Some("Workspace && !TextInput")),
        KeyBinding::new("shift-down", ExtendDown, Some("Workspace && !TextInput")),
        KeyBinding::new("cmd-a", SelectAll, Some("Workspace && !TextInput")),
        KeyBinding::new("cmd-c", CopyFiles, Some("Workspace && !TextInput")),
        KeyBinding::new("cmd-x", CutFiles, Some("Workspace && !TextInput")),
        KeyBinding::new("cmd-v", PasteFiles, Some("Workspace && !TextInput")),
        KeyBinding::new("cmd-alt-v", MovePasteFiles, Some("Workspace && !TextInput")),
        KeyBinding::new(
            "cmd-backspace",
            TrashSelected,
            Some("Workspace && !TextInput"),
        ),
        KeyBinding::new(
            "cmd-alt-backspace",
            PermanentDeleteSelected,
            Some("Workspace && !TextInput"),
        ),
        KeyBinding::new("escape", EscapeAction, Some("Workspace && !TextInput")),
        KeyBinding::new("escape", EscapeAction, Some("ModalOpen && !TextInput")),
        // 全局应用快捷键
        KeyBinding::new("cmd-q", QuitApp, None),
        KeyBinding::new("cmd-n", NewWindow, None),
        // 窗口级快捷键（打开模态弹窗时隔离，避免穿透操作底层标签页或搜索框）
        KeyBinding::new("cmd-t", NewTab, Some("!ModalOpen")),
        KeyBinding::new("cmd-w", CloseTab, Some("!ModalOpen")),
        KeyBinding::new("cmd-shift-t", ReopenTab, Some("!ModalOpen")),
        KeyBinding::new("ctrl-tab", NextTab, Some("!ModalOpen")),
        KeyBinding::new("ctrl-shift-tab", PrevTab, Some("!ModalOpen")),
        KeyBinding::new("cmd-1", SelectTab1, Some("!ModalOpen")),
        KeyBinding::new("cmd-2", SelectTab2, Some("!ModalOpen")),
        KeyBinding::new("cmd-3", SelectTab3, Some("!ModalOpen")),
        KeyBinding::new("cmd-4", SelectTab4, Some("!ModalOpen")),
        KeyBinding::new("cmd-5", SelectTab5, Some("!ModalOpen")),
        KeyBinding::new("cmd-6", SelectTab6, Some("!ModalOpen")),
        KeyBinding::new("cmd-7", SelectTab7, Some("!ModalOpen")),
        KeyBinding::new("cmd-8", SelectTab8, Some("!ModalOpen")),
        KeyBinding::new("cmd-9", SelectTab9, Some("!ModalOpen")),
        KeyBinding::new("cmd-shift-n", NewFolder, Some("!ModalOpen")),
        KeyBinding::new("cmd-f", FocusFolderSearch, Some("!ModalOpen")),
        KeyBinding::new("cmd-shift-f", FocusGlobalSearch, Some("!ModalOpen")),
        KeyBinding::new("cmd-l", FocusAddressBar, Some("!ModalOpen")),
        KeyBinding::new("cmd-\\", ToggleSidebar, Some("!ModalOpen")),
        KeyBinding::new("cmd-shift-b", ToggleBookmarkBar, Some("!ModalOpen")),
        KeyBinding::new("cmd-alt-b", OpenBookmarks, Some("!ModalOpen")),
        KeyBinding::new("cmd-d", ToggleBookmarkCurrent, Some("!ModalOpen")),
        KeyBinding::new("cmd-alt-s", OpenSessions, Some("!ModalOpen")),
        // macOS GPUI 会将非字母键的 Shift 组合规范化为移位字符（⌘⇧. -> cmd->），同时保留 cmd-shift-. 兼容其他布局
        KeyBinding::new("cmd->", ToggleHidden, Some("!ModalOpen")),
        KeyBinding::new("cmd-shift-.", ToggleHidden, Some("!ModalOpen")),
        KeyBinding::new("cmd-shift-v", ToggleViewMode, Some("!ModalOpen")),
        KeyBinding::new("cmd-enter", PinSearchAsTab, Some("!ModalOpen")),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{KeyContext, Keymap, Keystroke};
    use std::any::TypeId;

    #[test]
    fn toggle_hidden_binds_both_macos_shifted_period_forms_outside_modals() {
        let keymap = Keymap::new(keybindings());
        let workspace = [KeyContext::parse("Workspace").unwrap()];
        let modal = [KeyContext::parse("ModalOpen").unwrap()];

        for raw in ["cmd->", "cmd-shift-."] {
            let stroke = Keystroke::parse(raw).unwrap();
            let (matched, _) = keymap.bindings_for_input(std::slice::from_ref(&stroke), &workspace);
            assert!(
                matched
                    .iter()
                    .any(|b| b.action().type_id() == TypeId::of::<ToggleHidden>()),
                "{raw} should resolve to ToggleHidden in Workspace"
            );
            let (modal_matched, _) =
                keymap.bindings_for_input(std::slice::from_ref(&stroke), &modal);
            assert!(
                modal_matched.is_empty(),
                "{raw} must not trigger ToggleHidden while ModalOpen"
            );
        }
    }
}
