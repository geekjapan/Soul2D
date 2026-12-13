[日本語](../ja/06-vtuber-studio.md)

# Perform a model in VTuber Studio

## First performance

Use a desktop Chromium browser, Python 3.10 or newer and a release build with the editor and core in the
same directory. Python must be on PATH as `python3` (`python.exe` on Windows). Save your INX or INP and
press **VTuber Studio** in the editor toolbar. Studio opens the saved file in an isolated process.
Use **Stop Studio** to close that session. To start from a terminal in the repository, run:

```sh
./out/rust/release/soul2d-editor --studio model.inx
```

For one performer on a multicore machine, try `--studio --workers 4 model.inx`, render size 384
and a target of 60 fps. Each worker loads a separate copy of the model. Choose 1–4 workers.
The default is 1 and two performers require 1. More workers can improve throughput at the cost of
memory and input latency. Check the viewer and reduce the render size if motion lags.

The browser starts with a synthetic performance. Set **Zoom** to 2.7 and **Vertical** to −0.5 for a
typical full-body portrait. Choose **Animation** for an existing clip, or **Idle** for a neutral pose.
An expression key leaves clip playback. Check **Parameter mapping** for a model with different names.
Map each signal to a distinct animated axis. Unbound controls do not deform artwork. **Save profile**
downloads mappings, neutral offsets and motion settings. **Load profile** checks the model path and
parameter layout. Opening a profile never starts devices.

## Camera and microphone

Microphone input works without tracking files. Camera input uses local MediaPipe Tasks Vision and three
models. Download them explicitly once. Only use files from the verified installer. The commands below
use the repository root. Set `SOUL2D_STUDIO_ASSETS` to the absolute output directory before launching
the editor for toolbar access.

```sh
python3 -I tools/studio/fetch.py out/tracking
./out/rust/release/soul2d-editor --studio --assets out/tracking model.inx
```

Select **Camera**, optionally **Shoulders & hands**, and/or **Microphone**. Press **Start devices**
and allow the browser prompt. Face straight ahead and press **Set neutral**. Raise **Filter** for noisy
input or lower it for less lag. **Lead** predicts small changes. With the microphone active, its level
controls mouth opening. It does not identify phonemes. Turn off **Auto blink** to use only tracked blinks.
**Hair spring** adds a procedural response to head movement. It does not evaluate a Cubism physics file.
A missing face relaxes toward idle. **Stop** releases the local devices. **Away** covers a performer but
keeps devices active. Input images and microphone samples stay in the local browser.

## Output

Use **Open output** for a clean view. **Copy OBS URL** copies a read-only URL for an OBS Browser Source
at 960 × 540. Keep the control page running. Select transparent, green, blue or dark backgrounds.
The control URL grants control for the session. Keep both URLs private and update OBS after restarting.
**Record WebM** saves the composed canvas without audio in supported browsers. The recording stops
automatically around 128 MiB. The fps control is a target. Use smaller render sizes for slower machines.
Browser throttling of background tabs can affect live output.

For a virtual camera, install NumPy and pyvirtualcam into the launching Python environment and configure
an OS camera backend such as v4l2loopback or OBS Virtual Camera. Run the host directly with that Python.
Choose a solid background. The device receives RGB at 960 × 540 and repeats the latest frame at 30 fps.

```sh
python3 -I tools/studio/host.py --core out/rust/release/soul2d-core --virtual-camera model.inx
```

## External controls and two performers

```sh
./out/rust/release/soul2d-editor --studio --osc-port 39540 first.inx second.inx
```

Choose the performer before changing its source. Use **External tracker** for local UDP signals.
OSC, VMC and the optional phone bridge are described in the [protocol](../../../doc/vtuber-studio-spec.md).
The local receiver is unauthenticated and accepts events from other applications on this computer.
Omit the port if unused. A second performer can play a clip or use a different source.
Camera and gamepad inputs are shared. **Gamepad** uses the first connected browser controller.
Left stick controls head direction, right stick tilt and gaze, shoulder buttons eyelids and right trigger mouth.

With the control page focused and outside an input, keys **1–5** select neutral, smile, surprise, sad and
wink. **6–8** trigger hearts, confetti and away. A Stream Deck can send these keys or use local events.
Use **Quit** to end the session. Closing a browser tab alone does not stop the host.
