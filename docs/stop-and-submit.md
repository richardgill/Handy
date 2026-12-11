# Stop & Submit (local experiment)

Stop & Submit is disabled by default. With Handy fully quit, edit `~/Library/Application Support/com.pais.handy/settings_store.json`. Add or update these two keys inside the existing `settings` object without replacing your other settings:

```json
{
  "settings": {
    "stop_and_submit_enabled": true,
    "auto_submit": false
  }
}
```

Handy fills in `settings.bindings.stop_and_submit` if it is missing:

```json
{
  "id": "stop_and_submit",
  "name": "Stop & Submit",
  "description": "Finishes the current recording, pastes the transcription, and presses Return.",
  "default_binding": "enter",
  "current_binding": "enter"
}
```

Only unmodified `enter` (or the alias `return`) is supported. Don't assign it to another Handy shortcut. To disable Stop & Submit, set `stop_and_submit_enabled` to `false` and restart.

Restart Handy and use **Handy Keys**, **Hold or Toggle**, **Paste Method: Cmd+V**, and **Auto Submit: Off**. Tap your dictation shortcut to start, then tap it again to paste without sending. Or press Return during the recording to stop, paste, and send a single plain Return. Escape still discards.

The shortcut only captures a new press during an active recording. It consumes the captured key's repeats and release even if recording has already stopped. New presses at any other time pass through. Secure Input can make the shortcut unavailable.

On macOS, Stop & Submit only sends Return for clipboard-based paste methods, after a clipboard read and while the paste destination app is still frontmost. macOS reports the read, not whether the destination accepted the text; clipboard readers that ignore concealment markers can also produce a receipt. Direct typing, external scripts, and Paste Method: None do not send Return on this action. Regular stop still honors the normal Auto Submit settings.

## Linux builds and testing

Linux uses the normal Handy paste and Auto Submit path for the active take. It relies on the [Handy Keys patch](../patches/handy-keys-evdev.patch), which must be applied to the writable vendored `handy-keys` 0.3.5 crate before compiling. The `nix-private` build does this in its Linux `postPatch` step.

Test in an X11 or XWayland input field. A keyboard Handy Keys cannot grab will not trigger the shortcut. Return held before recording, Return while idle, and unsupported chords should pass through normally.
