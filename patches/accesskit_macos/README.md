# accesskit_macos 0.26.3, patched

A vendored copy of `accesskit_macos` 0.26.3 whose `src/subclass.rs` is the
version from upstream 0.27.2 (accesskit PR #835).

`SubclassingAdapter::drop` used to restore the NSView's original class
unconditionally. On a Touch Bar Mac, AppKit observes the view's `nextResponder`
with key-value observing, which subclasses the view on top of the adapter's
dynamic subclass; restoring the class therefore removed AppKit's KVO subclass,
and the next display cycle aborted the process with `NSRangeException` from
`-[_NSTouchBarFinderObservation invalidate]`.

0.27.2 leaves a KVO-wrapped class alone, which is safe because the subclass is
harmless once its associated object is cleared.

GPUI's macOS backend requires `^0.26`, so the fix cannot be taken from 0.27.
Delete this directory and the `[patch.crates-io]` entry in the workspace
`Cargo.toml` once GPUI moves to `accesskit_macos` 0.27.
