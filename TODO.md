# TODO

## Keep the executed SQL statement selected after running

- **Status:** Unresolved
- **Location:** `src/ui/sql_editor.rs` (`sql_to_run` and `gutter_statement_to_run`)
- **Observed behavior:** Clicking Run briefly selects the SQL statement, then the selection disappears. The editor does not retain focus with the statement selected.
- **Expected behavior:** After running a statement, keep the complete statement (or all complete statements covered by the selection) selected and return focus to the SQL editor.
- **Attempts so far:** Restored the remembered selection with `window.defer` after the run-button event and tried applying focus before setting the selection. Neither approach keeps the selection visible.
- **Next step:** Trace GPUI's button click, focus, and editor selection event order. Apply the selection after the interaction has settled, then verify manually in the application for both toolbar Run and gutter Run.
