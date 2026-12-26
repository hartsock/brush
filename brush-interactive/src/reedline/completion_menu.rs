//! Keep an empty shell completion from opening a second line below the prompt.

use reedline::{
    ColumnarMenu, Completer, Editor, Menu, MenuEvent, MenuSettings, Painter, Suggestion,
};

/// Reedline displays a settled empty menu as "NO RECORDS FOUND". For shell
/// completion, a miss must leave the command and the next key with the editor.
/// Keep the standard menu for layout, selection, mouse input and pending work.
pub(super) struct CompletionMenu(pub(super) ColumnarMenu);

impl CompletionMenu {
    fn close_on_miss(&mut self) {
        if self.0.get_values().is_empty() && !self.0.results_are_provisional() {
            self.0.menu_event(MenuEvent::Deactivate);
        }
    }
}

impl Menu for CompletionMenu {
    fn update_values(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        self.0.update_values(editor, completer);
        self.close_on_miss();
    }

    fn update_working_details(
        &mut self,
        editor: &mut Editor,
        completer: &mut dyn Completer,
        painter: &Painter,
    ) {
        // Without quick completion, the first request happens during layout.
        self.0.update_working_details(editor, completer, painter);
        self.close_on_miss();
    }

    fn can_partially_complete(
        &mut self,
        values_updated: bool,
        editor: &mut Editor,
        completer: &mut dyn Completer,
    ) -> bool {
        let completed = self
            .0
            .can_partially_complete(values_updated, editor, completer);
        self.close_on_miss();
        completed
    }

    fn settings(&self) -> &MenuSettings {
        self.0.settings()
    }

    fn is_active(&self) -> bool {
        self.0.is_active()
    }

    fn set_active(&mut self, active: bool) {
        self.0.set_active(active);
    }

    fn clear_input(&mut self) {
        self.0.clear_input();
    }

    fn menu_event(&mut self, event: MenuEvent) {
        self.0.menu_event(event);
    }

    fn can_quick_complete(&self) -> bool {
        self.0.can_quick_complete()
    }

    fn reset_position(&mut self) {
        self.0.reset_position();
    }

    fn replace_in_buffer(&self, editor: &mut Editor) {
        self.0.replace_in_buffer(editor);
    }

    fn menu_required_lines(&self, terminal_columns: u16) -> u16 {
        self.0.menu_required_lines(terminal_columns)
    }

    fn menu_string(&self, available_lines: u16, use_ansi_coloring: bool) -> String {
        self.0.menu_string(available_lines, use_ansi_coloring)
    }

    fn min_rows(&self) -> u16 {
        self.0.min_rows()
    }

    fn get_values(&self) -> &[Suggestion] {
        self.0.get_values()
    }

    fn results_are_provisional(&self) -> bool {
        self.0.results_are_provisional()
    }

    fn is_awaiting_first_answer(&self) -> bool {
        self.0.is_awaiting_first_answer()
    }

    fn selection_at(
        &self,
        column: u16,
        menu_row: u16,
        terminal_columns: u16,
        available_lines: u16,
    ) -> Option<usize> {
        self.0
            .selection_at(column, menu_row, terminal_columns, available_lines)
    }

    fn set_selection(&mut self, index: usize) {
        self.0.set_selection(index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A first lookup may have no items yet. Dismissing it before the
    /// completer finishes would prevent the editor from polling it again.
    #[test]
    fn empty_menu_waits_for_a_final_answer() {
        struct Pending;
        impl Completer for Pending {
            fn complete(&mut self, _line: &str, _pos: usize) -> reedline::CompletionResult {
                reedline::CompletionResult::Pending
            }
        }

        let mut menu = CompletionMenu(ColumnarMenu::default());
        let mut editor = Editor::default();
        menu.menu_event(MenuEvent::Activate(true));
        menu.update_values(&mut editor, &mut Pending);
        assert!(menu.is_active());
        assert!(!menu.is_visible());

        menu.update_values(&mut editor, &mut reedline::DefaultCompleter::default());
        assert!(!menu.is_active());
    }
}

// Model: gpt-6.3-astra | Harness: Codex CLI | Operator: Shawn Hartsock | Time: 22:02 EST | Date: 2026-12-25
