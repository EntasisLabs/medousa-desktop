This is the crates.io `rndr_render` 0.9.0 release
(SHA-256 `d718d98f03116ff1d1d36ffe7f5dc901993804eeb5fd5052982275179f96a464`).
Native Desktop temporarily patches `src/a11y.rs`: AccessKit relations may
reference only nodes present in the same projection. This does not disable
native accessibility or suppress errors from the platform adapter. Remove the
Cargo patch once the same fix ships in the upstream renderer.
