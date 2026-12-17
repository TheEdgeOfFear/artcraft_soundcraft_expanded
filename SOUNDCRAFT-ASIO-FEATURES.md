# SoundCraft ASIO Edition (V1.3) — Features Added Above Standard SoundCraft

**Base Version:** SoundCraft v0.21.0 (pure-Rust open-source DAW, upstream `storytold/soundcraft`)  
**Edition Release:** V1.3 (`TheEdgeOfFear/artcraft_soundcraft_expanded` v1.2 + Unified `storytold/loopcraft` Studio + Built-in Open-Source Plugin Portal)  
**Target Platform:** Windows x86_64 (native Steinberg ASIO enabled via `--features asio`)

This document summarizes every feature, DSP plugin, hardware integration, workflow improvement, and engine enhancement implemented in **SoundCraft ASIO Edition V1.3** above standard upstream SoundCraft.

---

## 0. Unified LoopCraft Studio + Rack & Beat Workstation + Open-Source Plugin Portal (V1.2 – V1.3)

- **Unified LoopCraft Studio (`crates/loopcraft/*`, `crates/dsp/src/plugins/loopcraft_bridge.rs`, `crates/ui-egui/src/loopcraft_studio.rs`) — New in V1.3**:
  - Accessible via the top bar (**LoopCraft**), **Window > LoopCraft Studio**, or `Ctrl+Shift+L` (supports both a second-monitor OS window and docked mode).
  - Embeds the full **LoopCraft** pattern-based workstation (`Channel Rack`, `Piano Roll`, `Playlist`, `Mixer`, `33 FX`, `13 Instruments + SoundFont 2 .sf2 Player`, `4 Demo Songs`), routed through SoundCraft's single ASIO audio callback via `loopcraft_studio` (`ExternalStereoRenderer`) so there are no single-instance ASIO driver conflicts.
  - **SoundCraft <-> LoopCraft Bridge Toolbar**: 1-click **Route to SoundCraft ASIO**, **Sync Transport & BPM**, **Demo Songs** switcher, **Send Pattern MIDI -> SoundCraft**, **Send Song MIDI -> SoundCraft**, **Print Audio -> SoundCraft Timeline**, **Print Stems -> SoundCraft** (per-insert offline stem extraction), **Load Convolver IR (.wav)...**, and automatic sharing of SoundCraft's Plugin Portal VST3 folder (`%LOCALAPPDATA%\Programs\Common\VST3\SoundCraft-Portal`).
  - **SFZ Multisample Player (`crates/dsp/src/plugins/sfz_player.rs`)**: Clean-room `.sfz` parser + 32-voice allocation-free multisample instrument (`sfz_player`) with lock-free bank loading (`Load .sfz...`) and built-in warm tine fallback.
  - **Core Library (`crates/ui-egui/src/rack/core_library.rs`)**: 32 factory presets spanning 7 categories (`Bass`, `Leads`, `Pads & Keys`, `Drums & Beats`, `Guitar & Metal`, `FX Chains`, `Mastering`) with instant Load & Audition.
  - **Transient Loop Slicer & Groove Pool (`crates/ui-egui/src/rack/step_sequencer.rs`)**: Energy-onset transient slicing (`Slice Audio Loop -> 16 Pads...`) with BPM estimation + 1-bar pattern generation and 9-template Groove & Swing Pool for Step Sequencer and MIDI clips.

- **Modular Rack & Beat Workstation (`crates/ui-egui/src/rack/`, `crates/engine/src/cmd/rack.rs`, `crates/dsp/src/plugins/drum_rack.rs`, `crates/dsp/src/plugins/rack_mod.rs`)**:
  - Accessible via the top bar (**Rack & Beats**), **Window > Rack & Beat Workstation**, or `Ctrl+Shift+R`. Works seamlessly with built-in DSP, hosted VST3, hosted CLAP, and plugins installed from the Open-Source Plugin Portal.
  - **Phase 1 — Device Rack, 32 Macro Controls & `.scrack.json` Presets**: Horizontal tactile rack strip (Instrument + Insert slots A..J) with bypass, native VST3/CLAP GUI launch, quick inline sliders, reorder/copy/remove, **32 Macros** (Bank A 1–16 / Bank B 17–32, Dial or Switch mode, click-to-map onto any stock/VST3/CLAP parameter), inline `+ Add Device` drawer (Stock DSP / Installed VST3 & CLAP / 1-click Portal Install), starter rack templates, and portable `.scrack.json` preset save/load (`rack.save_preset`, `rack.load_preset`).
  - **Phase 2 — Polyrhythmic Step Sequencer, 16-Pad Hybrid Drum Rack & MIDI Generators**: New pure-Rust `drum_rack` instrument plugin (16 velocity-sensitive pads on MIDI notes 36–51, per-pad `.wav`/`.flac` sample loading or synthesized drum core, level/pan/tune/decay/filter/drive, choke groups 1–4, live hit flash), multi-lane polyrhythmic Step Sequencer (per-lane length/rate/direction/Euclidean fill, per-step velocity, probability/chance, ratchets 1x–4x, micro-timing, gate, pitch offset, swing), live virtual MIDI playback, **MIDI Generators & Transformations** (`rack.midi_generate`: Euclidean, Arp, Chords, Bassline, Scale Snap, Humanize, Reverse, Double/Half Time), and 1-click **Commit Pattern to Timeline** (`rack.commit_pattern`).
  - **Phase 3 — Parallel Chains, Rack Modulators & Rear-Panel Patchbay**: 1-click Parallel FX Split (`Dry / Crush / Space`) and Layered Instrument Racks (`rack.create_parallel_chains`) with chain mixer and key-zone splits; 4 real-time **Rack Modulators** (Sine/Tri/Saw/Square/S&H LFO, Envelope Follower, 8-Step Modulator) targeting any stock/VST3/CLAP parameter; plus a visual **Rear-Panel Patchbay** with color-coded virtual cables (Audio, MIDI, Sidechain, Modulation) and inline sidechain patching. Also adds built-in `rack_utility` (automatable gain staging + Mid/Side width + mono bass + LFO tremolo) and `transient_shaper` (dual-envelope Attack/Sustain shaper + Soft/Hard Clipper).
  - **Phase 4 — Quantized Clip & Scene Launcher Grid + Retrospective MIDI Capture**: Tracks x 8 Scenes looping clip matrix with Launch Quantization (`Free`, `1/4`, `1/2`, `1 Bar`, `2 Bars`), per-slot Follow Actions (`Loop`, `Next`, `Prev`, `Random`, `Stop`), live **Record Performance to Arrangement** (`rack.commit_scene_recording`), and always-on lock-free **Retrospective MIDI Capture** (`MidiFeed::snapshot_retrospective` + `rack.capture_retrospective`) that recovers recent playing even when Record was not armed.

- **Native One-Click Open-Source Plugin Manager (`plugin_portal.rs`)**:
  - Integrated directly inside SoundCraft with dedicated entry points in the top bar (**Plugin Portal** button), **Studio Tools > Plugin Portal (SWTDR34MZ)**, the Mixer Insert and Instrument menus (**Get Free Plugins (Plugin Portal)...**), **Window > Plugin Portal** (`window.plugin_portal`), and **Setup > Preferences > Plugins**.
  - **Live Release Catalog Sync**: Fetches `https://swtdr34mz-afk.github.io/releases.json` in the background (with a built-in 49-plugin offline catalog fallback covering Synths, Drum Machines, and FX) and automatically discovers any newly published desktop VST3/CLAP plugins.
  - **Search & Category Filters**: Filter instantly by **All**, **Synths**, **Drums**, **FX**, **Installed**, or **Updates**, plus live keyword search across names and descriptions.
  - **One-Click Install, Update, Update All & Remove**: Downloads platform archives (`-Windows.zip` / `-macOS.zip` / `-Linux.tar.gz`) in a background worker, safely extracts `.vst3` (and `.clap`) bundles with zip-slip path traversal protection directly into the per-user VST3 folder (`%LOCALAPPDATA%\Programs\Common\VST3\SoundCraft-Portal` on Windows — no admin rights required), tracks installed versions in `installed.json`, and **automatically rescans VST3 plugins** so newly installed plugins appear immediately in Mixer Inserts and Instrument slots without restarting.

---

## 1. Windows ASIO & Low-Latency Recording Engine

- **Native Steinberg ASIO Driver Support**: Built with `cpal/asio` enabled via [build-asio.ps1](build-asio.ps1) so Windows audio interfaces (Focusrite, Audient, Universal Audio, RME, Behringer, SSL, Axe-Fx/Quad Cortex USB audio, ASIO4ALL, etc.) run natively in ASIO mode alongside WASAPI.
- **Adaptive Low-Latency Render Blocks & Live Latency Readout**: The realtime callback renders at the active device buffer quantum (down to 32-128 samples on ASIO) and displays the live estimated round-trip buffer latency in milliseconds inside **Setup > Playback Engine**.
- **Manual Recording Latency Offset Compensation**: Added a persistent **Recording Latency Offset (-50.0 to +50.0 ms, 0.1 ms steps)** control in **Setup > Playback Engine** (`AudioConfig::recording_offset_tenths_ms`) that shifts newly recorded audio takes into sample-tight lock with the grid.
- **Dynamic Hardware Input Enumeration**: Replaced the hardcoded 8-channel input limit in track I/O menus with dynamic discovery of stereo input pairs (`In 1-2`, `In 3-4`, ...) and individual mono inputs (`In 1`..`In N`, minimum 16, scaling up to 64 channels with the active interface).

---

## 2. Stock Guitar & Heavy Metal DSP Plugin Suite

Five new pure-Rust, zero-allocation realtime plugins registered in `soundcraft-dsp`, each with dedicated inline UI controls directly inside its plugin window and inside **Studio Tools > Guitar & Metal Rig**:

| Plugin ID | Menu Name | Category | Highlights |
|---|---|---|---|
| `neural_amp` | **Neural Amp (.nam / Tone3000)** | Harmonic | Clean-room pure-Rust `.nam` JSON inference engine (WaveNet dilated causal Conv1D + multi-layer LSTM) compatible with captures from `tone3000.com`, built-in high-gain metal tube amp fallback, tight input gate, 3-band tone stack + presence, quick 4x12 voicing switch. |
| `cab_ir` | **Guitar Cab IR Loader (Dual)** | Harmonic | Loads and blends two `.wav` cabinet impulse responses (Cab A + Cab B) with Cab B phase invert, 0-5 ms micro-delay phase alignment, HPF/LPF filters, and a built-in synthesized 4x12 closed-back metal cab default IR. |
| `metal_gate` | **Tight Metal Gate (Sidechain)** | Dynamics | Sub-millisecond attack (down to 0.05 ms), hysteresis, hold/release, attenuation range, Key Listen, and external DI sidechain keying for tight palm-muted metal gating. |
| `tuner` | **Chromatic Tuner (Extended Range)** | Other | Lock-free YIN fundamental pitch detector down to 28 Hz for 7- and 8-string drop tunings (Drop A, Drop G, F#0) and 5-string bass, with silent mute-output toggle and real-time cents bar. |
| `phase_align` | **Phase Align & Low-End Tightener** | Other | Sub-sample fractional delay (0-20 ms), independent L/R polarity invert, Mid/Side stereo width (0-200%), mono-bass-below-Hz crossover (20-300 Hz), and live stereo phase correlation meter. |

---

## 3. Sidechain Routing & Bus MIDI Triggering

- **True External Sidechain Routing (Stock & VST3)**:
  - Activated VST3 auxiliary input bus 1 (`kAux`) in `soundcraft-vst3-host` with zero-allocation sidechain staging buffers.
  - Added `Plugin::set_sidechain` across `soundcraft-dsp` and `soundcraft-mix` with dependency-aware Phase 2 execution so any bus (e.g., clean Guitar DI or Kick bus) can key inserts on any Audio, Instrument, Aux, Folder, or Master track with zero extra block latency.
  - Accessible via the **Sidechain Key** submenu on any occupied insert slot or via the registered command `mix.insert_sidechain`.
- **Triggering VST3/CLAP/Stock Plugins via MIDI on Bus / Aux / Folder Tracks**:
  - MIDI tracks can route directly to a Bus (or via sends and chained busses), delivering timeline MIDI and live MIDI input directly into VST3/CLAP/stock insert plugins hosted on Aux and Folder tracks (solving the common DAW limitation where bus inserts cannot receive MIDI triggers).
  - Muting the source MIDI track or seeking cleanly sends note-off releases to downstream bus inserts.

---

## 4. Multi-Monitor Workflow & Custom Plugin Paths

- **Undockable & Maximizable Mix Window**:
  - Detach the Mixer into a separate OS window to drag and maximize on a second monitor using **Ctrl+Shift+=**, **Window > Undock Mix Window**, or the dedicated top-bar button (in addition to standard **Ctrl+=** toggling).
- **Custom VST3 Plugin Folders & Rescan**:
  - Add, remove, and persist custom VST3 search directories and trigger an on-demand plugin rescan directly from **Setup > Preferences > Plugins**.
- **Unlimited Track Count**:
  - Verified no artificial 10-track cap; sessions support 64+ simultaneous audio, MIDI, instrument, aux, folder, VCA, and master tracks.

---

## 5. Hardware Control Surface & External MIDI Rig Integration

- **Out-of-the-Box Behringer X-Touch One (`0808-AAG`) Support**:
  - Native bidirectional Mackie Control Universal (MCU) protocol implementation (`crates/playback/src/mcu.rs` and `crates/ui-egui/src/control_surface.rs`) with automatic port detection.
  - Supports motorized 14-bit fader pickup/feedback, rotary V-Pot pan with LED ring feedback, jog wheel scrubbing, transport controls, Rec/Solo/Mute/Select LEDs, 7-character LCD scribble strip SysEx display, 7-segment timecode readout, and live channel level metering.
- **External Hardware MIDI Output & 24-PPQN MIDI Clock**:
  - Select any hardware MIDI output port in **Setup > Playback Engine** (`crates/playback/src/midi_out.rs`) and route MIDI tracks to `MIDI Out: <port>` to drive automated Program Change patch switches, CCs, and notes on external amp modelers (Quad Cortex, Axe-Fx, Kemper, Helix, ToneX) and hardware synths.
  - Optional 24-PPQN MIDI Clock + Start/Stop transport sync.

---

## 6. Heavy Metal & Guitar Production Speed Tools

Accessible from the top-bar **Studio Tools** button (**Guitar & Metal Rig** tab) and via registered commands:

- **1-Click Heavy Metal & Guitar Routing Templates (`session.metal_template`)**:
  - **Quad-Tracked Metal Guitars**: 4 mono guitar tracks (`Rhythm L 100`, `Rhythm R 100`, `Rhythm L 80`, `Rhythm R 80`) preloaded with `MetalGate -> NeuralAmp -> CabIR` feeding a stereo `Guitars Bus` (`EQ7 -> Compressor -> PhaseAlign` with mono bass below 100 Hz).
  - **Split Metal Bass Rig**: `Bass Clean Low` + `Bass Grit High` (`MetalGate -> NeuralAmp -> PhaseAlign`) feeding a stereo `Bass Bus`.
  - **Metal Drums + Parallel Crush**: Drum kit + parallel smash bus (`Compressor` 10:1 + `Saturator`) -> `Drums Master`.
  - **Guitar DI + Re-Amp (DI-Keyed Gate)**: Clean DI track (`Tuner`) routed to `DI Key Bus`, feeding a `Guitar Amp` strip (`NeuralAmp -> CabIR -> MetalGate`) with the post-amp gate automatically sidechain-keyed off the clean DI bus.
- **MIDI Drum Maps in Piano Roll**:
  - Switch the MIDI Editor toolbar between **Piano Keys**, **GM Drums**, **EZ / Superior**, **GetGood Drums**, and **Steven Slate** for labeled drum kit rows and diamond drum hit rendering.
- **Audio-to-MIDI Drum Trigger / Replacer (`audio.drum_trigger`)**:
  - Bandpass-filtered transient detector (configurable Threshold dB, Retrigger ms, HPF/LPF Hz, and target MIDI drum pitch) that generates a timeline-aligned, velocity-scaled MIDI track from acoustic drum audio.
- **Multi-Take Comping with Crossfades (`track.comp_promote_selection`)**:
  - Manage track take playlists, audition takes in 1 click, and promote any edit selection range onto the Main playlist (index 0) with automatic equal-power splice crossfades.

---

## 7. Studio Utilities & Modern DAW Workflow Additions

Also included in this build from Pro Tools and Cakewalk Sonar workflow adaptation:

- **Pinned Tracks in Edit Window (`track.pin`, `track.unpin_all`)**: Pin reference tracks, drum buses, or click/tempo tracks to stay locked at the top of the Edit timeline while scrolling large sessions.
- **Windows Native Dark Titlebar & High-DPI UI Scaling**: Native Windows DWM dark titlebar styling and crisp UI scaling controls in Preferences.
- **Batch Stem & Multi-Mix Bounce Queue (`file.batch_bounce`)**: Queue Full Mix, bus stems, and track groups with per-deliverable Integrated LUFS, True Peak (dBTP), and Peak (dBFS) loudness readouts.
- **MPE (MIDI Polyphonic Expression) Support (`track.mpe`)**: Preserves per-channel note, pitch bend, and pressure data across VST3 and CLAP instrument hosts.
- **Binaural Headphone Monitoring (`monitor.binaural`)**: Built-in surround-to-binaural headphone fold-down with support for loading custom `.wav` HRTF impulse files.
- **Local Offline Stem Separator (`audio.separate_stems`)**: Splits any audio track locally into Vocals, Drums, Bass, and Other using either the built-in pure-Rust STFT/HPSS separator (zero external dependencies) or an optional local Demucs CLI installation.
- **Local Speech-to-Text & Lyrics Search (`audio.transcribe_local`)**: Local Whisper CLI transcription plus `.srt`/`.lrc` import with playhead-synced clickable search.
- **Studio Utilities Hub**: Unified window containing **Guitar & Metal Rig**, **Track Manager & FX Chains** (`mix.fx_chain_save` / `mix.fx_chain_load`), **Sample Browser**, **Lyrics & Speech Search**, **Signal Probe / Reference A-B / Binaural**, and **Local Stem Separator**.

---

## 8. Quick Start & Portable Deployment

1. **Running on Windows**:
   - Launch `soundcraft.exe` directly from this folder (standalone portable executable; no installer required).
   - Open **Setup > Playback Engine**, choose **ASIO** as the Audio System, select your ASIO interface, and pick a low buffer size (64-128 samples for live guitar tracking).
2. **Loading Tone3000 `.nam` Amp Captures**:
   - Insert **Harmonic > Neural Amp (.nam / Tone3000)** on a guitar track, or open **Studio Tools > Guitar & Metal Rig**.
   - Click **Load .nam (Tone3000)...** and pick any `.nam` file downloaded from `https://www.tone3000.com`.
   - Pair it with **Harmonic > Guitar Cab IR Loader (Dual)** to load `.wav` cabinet IRs (or enable **Quick 4x12 Voicing** directly in Neural Amp).
3. **Rebuilding from Source (Windows ASIO)**:
   - Requires Rust toolchain, LLVM (`libclang.dll`), and MSVC Build Tools.
   - Run `.\build-asio.ps1` from the repository root.
