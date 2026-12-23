# midi

Pure Standard MIDI File (SMF 0 and SMF 1) reader, writer, and tempo map for music authoring (issue #1877).

## Scope

- Reads and writes SMF format 0 (single track) and format 1 (multi-track synchronous) files.
- Enforces bounded event counts, track counts, and variable-length quantity (VLQ) delta times.
- Supports running status on read and preserves unknown meta-events and SysEx payloads losslessly.
- Builds deterministic tempo maps (`TempoMap`) with `tick_to_seconds` and `tick_to_sample` conversions across tempo changes.
- Rejects malformed chunk lengths, truncated tracks, and unsupported SMPTE time divisions cleanly.
