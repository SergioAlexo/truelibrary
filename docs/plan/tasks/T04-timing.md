# T04: truelib-timing: codec probing, encoder delay, timing frames
Wave 1 · Depends on: T02 · Size M · Suggested: Sonnet (careful)

## Goal
Convert positions between each app's native timeline and the canonical gapless timeline (PLAN §4.3). This is what prevents the well-known "cues shifted by ~26–50 ms on MP3" problem.

## Background
- MP3 encoders add an encoder delay (LAME typically 576 samples) and the decoder adds 529 samples; LAME/Xing "Info" header stores the encoder delay and padding (12 bits each, in the LAME extension). Files without a LAME header have unknown delay.
- Different DJ apps do or don't remove these delays. Which app does what is **not assumed** here; T26 measures it from real fixtures. T04 only provides the machinery and a config table with defaults = `Gapless`.
- AAC (m4a) has priming samples (typically 2112) stored in the `iTunSMPB` atom or edit list.

## Files
`crates/truelib-timing/**` only.

## Deliverables
1. `probe(path) -> Result<AudioProbe>`: codec, sample rate, channels, duration (gapless), bitrate, plus for MP3: `has_xing`, `has_lame`, `encoder_delay`, `padding`, `first_frame_offset_bytes`, `lame_version`; for AAC: priming/remainder from `iTunSMPB` or `elst`. Parse the MP3 header bytes yourself (spec-based), use `symphonia` only for duration/sample rate cross-checks.
2. `to_canonical(pos_native_ms, frame: &TimingFrame, probe: &AudioProbe) -> Ms` and `from_canonical(...)`. Semantics:
   - `Gapless` → identity.
   - `OffsetMs(x)` → `native - x`.
   - `Mp3EncoderDelayIncluded` → subtract `encoder_delay / sample_rate` (only for MP3 with LAME header; otherwise identity + warning flag).
   - `Mp3EncoderAndDecoderDelayIncluded` → subtract `(encoder_delay + 529)/sr`; if no LAME header use 576+529 as the assumed default and set a `guessed` flag.
3. `TimingTable`: data-driven mapping `(FormatId, Codec, has_lame_header: bool) -> TimingFrame`, loaded from `crates/truelib-timing/timing.toml` (embedded with `include_str!`), all entries `Gapless` for now, with comments "calibrated by T26". Format crates call `truelib_timing::frame_for(format_id, &probe)`.
4. A probe cache keyed by (path, size, mtime) so converting a 20k-track library doesn't re-read files twice.
5. Graceful degradation: missing audio file → `Gapless` + `Loss`-able warning; never fail the whole conversion.

## Acceptance
Unit tests against T03's fixture MP3s (if T03 isn't merged yet, generate tiny MP3 byte fixtures by hand in the test: a valid Xing/LAME frame with known delay/padding). Tests for every TimingFrame both directions; round-trip `from(to(x)) == x`.
