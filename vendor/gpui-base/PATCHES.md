# Local patches to gpui-base

This directory is gpui-base 1.1.0 as published on crates.io (Apache-2.0), used
through `[patch.crates-io]` in `Cargo.toml`. `tests/`, `benches/`,
`Cargo.lock`, `Cargo.toml.orig` and the matching manifest sections are left out.

## A drag from a table cell is no longer confined to that cell

- Where: `src/text_selection.rs`, `CONFINE_DRAG_TO_TABLE_CELL = false`.
- Upstream: longbridge/gpui-kit PR #3646 keeps a drag that starts in a table
  cell inside that cell. It was made for data tables.
- Why it breaks here: email HTML uses tables for page layout. A downward drag
  starts inside a cell and selected only that cell, while the same drag upward
  usually starts outside any cell and selected every line in between.
- Effect: a selection flows across cells and rows, as in a browser.
- Test: `crates/outlook-app/src/views/selection_direction_tests.rs`.

## Upgrading gpui-kit

Copy the new gpui-base here and apply the change again, or delete this directory
and the `[patch.crates-io]` entry once upstream offers a way to turn the rule
off.
