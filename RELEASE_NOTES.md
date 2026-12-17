# SoundCraft ASIO Edition v1.3 (Enhanced) — Release Notes

## What's New in v1.3 Enhanced

- **Unified LoopCraft Studio Integration (`storytold/loopcraft` merged into SoundCraft — `Ctrl+Shift+L` / Top-Bar `LoopCraft` Button)**:
  - Embedded the full pure-Rust **LoopCraft** pattern-based workstation (`loopcraft-dsp`, `loopcraft-midi`, `loopcraft-project`, `loopcraft-audio`, `loopcraft-audiofile`, `loopcraft-engine`, `loopcraft-plugins`, `loopcraft-ui-egui`) directly inside SoundCraft ASIO Edition, runnable either in its own second-monitor OS window (`Pop Out Window`) or docked inside SoundCraft.
  - Includes LoopCraft's **Channel Rack & Step Sequencer**, **Piano Roll** (slides, portamento, ghost notes, chord/scale stamps, velocity/pan/pitch/cutoff lanes, arpeggiator, strum, chop, humanize), **Playlist** (patterns, audio clips, automation clips, Performance Mode), **Mixer** (33 built-in FX, PDC, sidechain, vocoder, stutter, multiband), **13 built-in instruments** (Triple Osc, FM, SuperSaw, Wavetable, 32-partial Additive, Granular, String Ensemble, Pluck, Slicer, Drum Synth, Drum Pads, Sampler, and **SoundFont 2 `.sf2` player**), plus **4 built-in demo songs** (*First Light*, *After Hours*, *Rainy Window*, *Tide Pools*).
- **Zero-Allocation Single-ASIO Audio Bridge (`loopcraft_studio`)**:
  - Wrapped LoopCraft's lock-free `Callback` + `Renderer` inside `soundcraft_dsp::plugins::loopcraft_bridge` so LoopCraft streams stereo audio directly through SoundCraft's single Windows ASIO callback without single-instance driver conflicts, and passes cleanly through SoundCraft inserts, sidechain routing, and Batch Stem Bounce.
- **SoundCraft <-> LoopCraft MIDI, Audio, Stem, IR & Plugin Portal Bridges**:
  - **Route to SoundCraft ASIO**: 1-click creation/monitoring of the `LoopCraft Studio` bridge track.
  - **Send Pattern MIDI -> SoundCraft** & **Send Song MIDI -> SoundCraft**: Exports LoopCraft pattern or playlist MIDI notes (scaled from LoopCraft's `PPQ = 96` to SoundCraft's `960` TPQ) directly onto SoundCraft MIDI/Instrument tracks to trigger any SoundCraft VST3, CLAP, Portal (`BA-55`, etc.), `sfz_player`, or `drum_rack` instrument.
  - **Print Audio -> SoundCraft Timeline** & **Print Stems -> SoundCraft**: Renders either LoopCraft's full stereo master mix or every active mixer insert stem separately via `Offline::span_output` directly onto individual SoundCraft Stereo Audio tracks.
  - **Load Convolver IR (.wav)...**: 1-click custom `.wav`/`.flac`/`.aif` impulse response loader wired directly into LoopCraft's Convolution Reverb on the active mixer insert.
  - **Sync Transport & BPM** & **Shared Plugin Portal Folder**: Lockstep Play/Stop and BPM sync, plus automatic registration of `%LOCALAPPDATA%\Programs\Common\VST3\SoundCraft-Portal` inside LoopCraft.
- **Clean-Room SFZ Multisample Player (`sfz_player`)**:
  - Pure-Rust `.sfz` multisample parser (`<control>`, `<global>`, `<group>`, `<region>`, note names, velocity splits, loop modes, amp ADSR) + 32-voice allocation-free polyphonic playback engine with lock-free bank hot-swapping (`Load .sfz...`), built-in warm electric-piano fallback tone, and `+ New SFZ Player` 1-click track creation.
- **Core Library Preset Browser (32 Factory Presets)**:
  - Searchable, category-filtered **Core Library (32 Presets)** inside the Device Rack (`Bass`, `Leads`, `Pads & Keys`, `Drums & Beats`, `Guitar & Metal`, `FX Chains`, `Mastering`) with 1-click **Load** and **Audition**.
- **Transient Loop Slicer -> 16-Pad Drum Rack & Groove Pool**:
  - **Slice Audio Loop -> 16 Pads...** (`Transients` energy-onset detection via `loopcraft_dsp::slice` + BPM estimate, or `Equal 16`) chops any `.wav`/`.flac`/`.mp3`/`.ogg` loop onto choke-grouped pads 1..16 of `drum_rack` and optionally generates a matching 1-bar 16-step chromatic MIDI clip.
  - **Groove & Swing Pool**: 9 non-destructive timing/velocity feel templates (`Straight 50%`, `MPC 16-Bit 54%–66%`, `Triplet Shuffle`, `Laid-Back Pocket`, `Pushed Energetic`, `Humanize Live`) applicable in 1 click to Step Sequencer lanes or SoundCraft MIDI clips.

---

# SoundCraft ASIO Edition v1.2 — Release Notes

## What's New in v1.2

- **Modular Rack & Beat Workstation (`Ctrl+Shift+R` / Top-Bar `Rack & Beats` Button)**:
  - **Device Rack & 32 Macro Controls**: Horizontal tactile rack strip for any track's Instrument + Insert chain (Stock DSP, VST3, CLAP, and Portal plugins) with bypass, native plugin UI launch, inline scrollable quick parameters, move/copy/remove, **32 Macros** (Bank A 1–16 / Bank B 17–32, Dial or Switch mode, click-to-map onto any stock/VST3/CLAP parameter), curated Starter Racks, inline `+ Add Device` browser, and portable **`.scrack.json` Rack Presets** (`rack.save_preset` / `rack.load_preset`).
  - **Polyrhythmic Step Sequencer & 16-Pad Hybrid Drum Rack (`drum_rack`)**: New pure-Rust 16-pad velocity-sensitive drum sampler/synthesizer (MIDI notes 36–51, per-pad `.wav`/`.flac`/`.aiff` sample loading or synthesized drum core, level/pan/tune/decay/filter/drive, choke groups 1–4, live hit flash) paired with a multi-lane polyrhythmic Step Sequencer (independent per-lane length, rate, direction, Euclidean quick-fill, per-step velocity, probability/chance, ratchets 1x–4x, micro-timing, gate, pitch offset, swing, live audition, and 1-click **Commit Pattern to Timeline** via `rack.commit_pattern`).
  - **MIDI Generators & Transformations (`rack.midi_generate`)**: Scale-aware Euclidean, Arpeggio, Chords, and Bassline generators plus Snap-to-Scale, Humanize, Reverse, Double-Time, and Half-Time transformations.
  - **Parallel Chains, Rack Modulators & Rear-Panel Patchbay**: 1-click Parallel FX Split (`Dry / Crush / Space`) and Layered Instrument Racks (`rack.create_parallel_chains`) with chain mixer and key-zone splits; 4 real-time **Rack Modulators** (Sine/Tri/Saw/Square/S&H LFO, Envelope Follower, 8-Step Modulator) targeting any Stock/VST3/CLAP parameter; plus a visual **Rear-Panel Patchbay** with color-coded virtual cables (Audio, MIDI, Sidechain, Modulation) and inline sidechain patching.
  - **Two New Utility & Dynamics DSP Plugins**: **`Rack Utility & Modulator`** (`rack_utility` — automatable gain staging, Mid/Side width, mono-bass crossover, L/R polarity invert, DC block, LFO tremolo) and **`Transient Shaper & Clipper`** (`transient_shaper` — dual-envelope Attack/Sustain designer with Soft/Hard Clipper ceiling).
  - **Quantized Clip & Scene Launcher Grid + Retrospective MIDI Capture**: Tracks x 8 Scenes looping matrix with Launch Quantization (`Free`, `1/4`, `1/2`, `1 Bar`, `2 Bars`), per-slot Follow Actions (`Loop`, `Next`, `Prev`, `Random`, `Stop`), live **Record Performance to Arrangement** (`rack.commit_scene_recording`), and an always-on lock-free **Retrospective MIDI Capture** ring buffer (`rack.capture_retrospective`) that recovers recent MIDI playing even when Record was not armed.
- **Built-in Open-Source Plugin Portal (SWTDR34MZ / P0RT4L Integration)**:
  - Integrated directly inside SoundCraft via the top-bar **Plugin Portal** button, **Window > Plugin Portal**, **Studio Tools > Plugin Portal**, and inside the Rack's **`+ Add Device`** drawer.
  - Live release catalog sync (`https://swtdr34mz-afk.github.io/releases.json`, with a 49-plugin offline fallback covering Synths, Drum Machines, and FX), keyword search, category/update filters, safe zip-slip-protected background installation into `%LOCALAPPDATA%\Programs\Common\VST3\SoundCraft-Portal` (no admin rights required), automatic VST3 rescanning, and **1-click `Load to Rack` / `Add FX to Track`** with instant on-demand bundle loading.

---

# SoundCraft ASIO Edition v1.1 — Release Notes

## What's New in v1.1

- **ASIO Full-Duplex Input Fix (Single-Instance ASIO Drivers)**: Fixed live audio input failing on single-instance Windows ASIO drivers (such as Behringer `STUDIO Series ASIO Driver`) where `cpal` returned `DriverAlreadyExists` on input enumeration once output was opened. The recorder now reuses the active ASIO `cpal::Device` handle directly so live guitar/mic input monitoring (`I`) and recording work immediately alongside ASIO output.
- **ASIO Device Dropdown Fix**: Fixed Windows single-instance ASIO drivers (such as Behringer `STUDIO Series ASIO Driver`) disappearing from the Output/Input dropdowns in **Setup > Playback Engine** once opened. Active ASIO drivers now stay listed and selectable.
- **Direct MIDI-to-Plugin Output Routing, Live MIDI Metering & VST3 MIDI Learn / Program Change**:
  - MIDI tracks can now route directly to any insert plugin on any Audio, Aux, Folder, Instrument, or Master track via the **Plugins (MIDI In)** section of the MIDI track's Output selector (e.g. `Audio 1 — Archetype Gojira (A)`), searchable in **Search outputs…**.
  - Added live **MIDI Activity Metering** on pure MIDI tracks so the track meter visibly responds to incoming footswitches (CC / Program Change), expression pedals, and notes.
  - Preserved exact incoming MIDI channels (1–16) on MIDI tracks and added 16-channel `IMidiMapping` lookup plus `kIsProgramChange` (`0xC0`) parameter forwarding in `soundcraft-vst3-host`, enabling live MIDI Learn (CC), expression pedal control, and preset switching from controllers like the Morningstar MC6MK2 even while the transport is stopped.
  - Added a **MIDI Input & Output Devices** panel (with enable checkboxes, live **Test** monitor, External MIDI Output selector, and 24-PPQN MIDI Clock) directly inside **Setup > Preferences > MIDI** and made **Playback Engine** scrollable so MIDI devices are never cut off.
- **Drag-and-Drop Inserts & Sends (Move & Duplicate Within/Across Tracks)**:
  - **Click & hold drag**: Reorder/move Inserts (`mix.insert_move`) and Sends (`mix.send_move`) within the same track (swaps if target slot is occupied) or across tracks.
  - **Shift + click & hold drag**: Move Inserts or Sends across tracks while preserving sidechain keys and full plugin state.
  - **Ctrl + click & hold drag**: Duplicate Inserts or Sends within the same track or across tracks, automatically snapshotting and copying full live VST3/CLAP plugin state, parameters, bypass, and sidechain assignments.
  - Includes a live floating **`Move:` / `+ Copy:`** ghost badge and drop-target border highlight; on Sends, drag the letter/bus name to move/copy and drag the right-edge fader icon to adjust send level.
- **Left-Aligned Top Menu Bar & Quick-Access `Audio / ASIO` Button**:
  - Added an always-visible **Audio / ASIO** button (opens **Setup > Playback Engine** in one click) and grouped **Audio / ASIO**, **Studio Tools**, **Batch Bounce**, and **Undock/Dock Mix** on the left side of the top menu bar right next to **Window**, leaving only the session title on the far right.
- **Control Surface MIDI Port Clarity**: Behringer X-Touch One / MCU ports are clearly labeled as `control surface` in **MIDI inputs** instead of `off`, preventing accidental WinMM conflicts while keeping bidirectional MCU control active.
- **All Preferences Tabs & Options Live (No Placeholders)**: Activated all 230 controls across **Display, Operation, Editing, Mixing, Metering, Processing, MIDI, Collaboration, and Synchronization** with per-machine persistence, draft OK/Cancel staging, folder pickers, fade curve presets, diagnostic log saving, language switching, and automatic timed **Session File Auto Backup** (`Operation > Auto Backup`).
- **All Setup & Top-Bar Menu Dialogs Implemented**:
  - **Track > Instrument**: Always accessible—creates a new **Instrument** or **MIDI** track directly when no Instrument track is selected, or opens the instrument plugin picker when one is selected.
  - **Setup Menu Dialogs**: Added modal dialogs for **Disk Allocation**, **Peripherals** (with embedded X-Touch One / MCU control surface settings), **Machine Track Arming Profiles**, **Video Sync Offset**, **Current Feet+Frames Position**, **Current Timecode Position**, **External Timecode Offset**, **Transcription Settings**, **MIDI Studio**, **MIDI Beat Clock**, **MIDI Input Filter**, and **Click/Countoff**.
  - **View > Mix Window Views**: Activated **Analog Saturation** (`ANALOG SAT` strip section + toggle) and **Delay Compensation** (`DELAY COMP` strip readout), plus **All** / **Minimal** presets.
  - **Event & Audio Analysis**: Activated **Add Key Change**, **Identify Beat**, **Renumber Bars**, **Tempo/Time/MIDI Operations** subitems, **Tempo Sync**, and Track/Clip **Audio Analysis**.

---

# SoundCraft ASIO Edition — Features Added Above Standard SoundCraft

**Base Version:** SoundCraft v0.21.0 (pure-Rust open-source DAW, upstream `storytold/soundcraft`)  
**Target Platform:** Windows x86_64 (native Steinberg ASIO enabled via `--features asio`)

This document summarizes every feature, DSP plugin, hardware integration, workflow improvement, and engine enhancement implemented in **SoundCraft ASIO Edition** above standard upstream SoundCraft.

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
