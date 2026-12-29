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

The same command accepts a self-contained [Iki v1 file](08-iki.md). Use `--studio avatar.iki`
to perform it directly. A recorded take opens as an editable INX copy.

For one performer on a multicore machine, try `--studio --workers 4 --height 1080 model.inx`.
Start at 384 px per model and 30 fps. Each worker loads a separate copy of the model. Choose 1 to 4 workers.
The default is 1 and two performers require 1. More workers can improve throughput at the cost of
memory and input latency. Check the viewer and reduce the render size if motion lags.

The browser starts with a synthetic performance. Set **Zoom** to 2.7 and **Vertical** to −0.5 for a
typical full-body portrait. Choose **Animation** for an existing clip, or **Idle** for a neutral pose.
An expression key leaves clip playback. Check **Parameter mapping** for a model with different names.
Map each signal to a distinct animated axis. Unbound controls do not deform artwork. **Save profile**
downloads mappings, neutral offsets and motion settings. **Load profile** checks the model path and
parameter layout. New profiles also recognize an identical copy of the model at another path,
and an edited model that still has every parameter and part the profile uses.
Opening a profile never starts devices.

## Camera and microphone

Microphone input works without tracking files. Camera input uses local MediaPipe Tasks Vision and three
models. Download them explicitly once. Only use files from the verified installer. The commands below
use the repository root. Set `SOUL2D_STUDIO_ASSETS` to the absolute output directory before launching
the editor for toolbar access.

```sh
python3 -I tools/studio/fetch.py out/tracking
./out/rust/release/soul2d-editor --studio --assets out/tracking model.inx
```

Select **Camera**, **Microphone**, or both. Add **Body & fingers** if needed. Press **Start devices**
and allow the browser prompt. Click **Refresh devices** to see device names after permission.
Select the camera and microphone for this performer and press **Start devices** to switch inputs.

If the desk says that access is blocked, allow the camera or microphone in the browser's settings for this page.
On macOS, also open **System Settings > Privacy & Security**, choose **Camera** or **Microphone**, and turn on the
browser that shows the desk. Then press **Start devices** again.

**Default microphone** follows the system default, which can change when you unplug a device.
To stay on a particular input, choose it by name in a recent Chromium browser. Studio stops that
microphone if it disappears from the browser's device list or the check fails. Other microphones
stay live. After reconnecting, press **Refresh devices**, check the selection for this performer
and press **Start devices** again.

Face straight ahead and press **Set neutral**. Your neutral pose stays in effect when you switch
sources or restart devices. **Reset pose** clears it. If the microphone disconnects, the camera
continues tracking your face and takes over mouth movement. Raise **Filter** for noisy
input or lower it for less lag. **Lead** predicts small changes. Turn off **Auto blink** to use only tracked blinks.
A missing face relaxes toward idle. **Stop** releases the local devices. **Away** covers a performer but
keeps devices active. Camera images stay in the browser. A recording includes the live microphone mix.

Use **Mic mix** to set program volume. Check the level meter, then toggle **Mute mix** to silence
the program. **Lip sensitivity** sets mouth response independently. Press **Stop** on each performer
to release that performer's devices.

## Speak and perform gestures together

1. Under **Lip sync**, choose **Mic level** for volume, **Face tracking** for the camera or
   **Mic vowels** to estimate Japanese vowels locally. Start the microphone, wait until the room is
   quiet and click **Room**. Hold a vowel at normal volume and click **Voice**. Hold each of A, I,
   U, E and O as you press its button. Green buttons show learned vowels. A profile stores spectral
   shapes and levels. It contains no audio. High notes, music and overlapping voices can confuse the estimate.
2. Under **Expressions**, name a look, select a parameter such as `ParamCheek` and click **Add**.
   Set its value. **Replace** fades toward that value. **Add from rest** adds the difference from the
   parameter's default. Choose a fade of 0–3 seconds and **Save & play**. Press **1** to release the look.
3. Under **Layered clips**, select a model animation and name the cue. Choose **Body & arms** or
   check individual controls and form nodes. Keep live eyes and speech by leaving their lanes unchecked.
   Start up to four cues with the performance buttons. The last cue takes priority on shared controls.
   Click a playing cue to fade it out. **Animation** as the main source plays the whole clip.
4. Enable **Secondary motion**. In **Hair & clothing**, select a target. Follow head or torso motion
   directly, or chain strands by following an earlier spring. Raise damping to settle faster. Negative
   strength reverses motion. Check for an unmapped target. These are Studio springs independent of Cubism.
   For an [Iki model](08-iki.md) this switch also runs the model's own springs and chains on live
   inputs. The **Hair & clothing** sliders adjust only the Studio springs.
5. Use **Save profile** for each performer. The profile remembers calibration, looks and cues for this
   model. Editing a clip or its controls can invalidate a stored mask. Save a new profile after changes.
   When moving to another computer, copy the INX and profile together. You can also rebuild a
   portrait with the same Soul2D version, source image, guide and correction images. Keep the original
   INX with profiles made in earlier versions. A model that looks identical can have a different file ID.

## Hands, outfits and shortcuts

1. For finger movement, use a rig with animated fingers or [add gloves to a portrait](portrait.md).
   Select **Camera** and **Body & fingers**, then **Start devices**. Keep your wrists and fingers
   in view. Open **Hands & shortcuts** to see missing controls. Use **Parameter mapping** to
   assign existing axes. A gesture can still trigger an expression on a model without fingers.
2. Under **Outfits**, switch existing parts to **Show** or **Hide**. Leave the rest on **Default**.
   Give the combination a name and choose **Save & wear**. For example, hide a ribbon and show
   a scarf already in the model. Use **Original** to return to the model's own switches.
   A hidden parent or zero opacity can keep a part invisible. Each performer holds up to 16 outfits.
3. In **Props**, choose **Add PNG**. Each performer can carry eight images up to 1024 × 1024
   and 6 MiB each. Choose **Follow** to attach an image to a part, or keep **Model frame** to
   place it within that performer's square. Change position, size, rotation and opacity live.
   Use **Behind model** to change sides. Move a prop up to draw it over others on the same side.
4. In **Hands & shortcuts**, select a trigger, then its action. Try **Left · open** with
   **Expression · smile**. Hold your palm open for about 0.2 seconds. Close it before repeating.
   Each hand supports open palm, fist, peace sign, pointing and pinching. Letter shortcuts
   control the selected performer. Choose **Unassigned** to remove a link.
5. **Save profile** includes the PNGs, visibility and links. Review the images before sharing.
   A video shows these changes. The editable take stores resolved parameter values. Keep the
   profile to reproduce outfits, props and links.

To trigger the first shortcut while a different window is active, start with `--osc-port 39540`.
Send `{"actor":0,"action":"cue1"}` to UDP 127.0.0.1 port 39540, or send a positive OSC integer
to `/studio/0/cue1`. Use 0 or 1 for the performer. For MCP use `studio_play` with
`{"actor":1,"action":"cue1"}`. MCP numbers performers from 1. The 16 shortcuts cover
`cue1` through `cue16`. A shortcut never starts hardware, a recording or a broadcast.

## Output

Choose 960 × 540 or 1920 × 1080 under **Program**. **Model** sets the resolution of each square avatar
layer. A 384 px layer scales up on a 1080p canvas. Raise **Model** to 1080 for full resolution if the
viewer keeps up. Check **Face** and **Body** for detector updates per second. The fps display counts
completed program frames. On browsers that report camera frame counts, each detector skips a repeated
frame. If the camera freezes, the pose expires even when the video clock keeps running. On other
browsers, repeated images can inflate the detector rate. **Face lost** appears when the most recent
face sample is 450 ms old. Tracking resumes automatically when a face is detected again. Check the microphone
separately if you still see **Mic disconnected**.

**Camera stalled** means that Studio has received no new picture for two seconds. If playback
paused while the camera track stayed active, Studio tries to resume it once. It keeps the same
camera and microphone. Check the camera if the warning persists. If necessary, switch to a break
scene before stopping and restarting capture.

If fresh pictures keep arriving while a detector is stuck, Studio restarts that detector once
after two seconds. The microphone and other detector stay active. If **Tracker stalled. Restart
capture.** persists, choose **Stop** and then **Start devices**. This interrupts both camera
and microphone input, so switch to a break scene first if you are live.

If the desk loses one picture from the local renderer, it skips that picture and continues recording
and broadcasting. If the connection fails again before a newer picture arrives or a render times out,
Studio stops the devices, recording and broadcast. If you see **Studio disconnected**, reopen Studio
and restart the devices and outputs you need.

Use **Open output** for a clean view. **Copy OBS URL** copies a read-only URL for an OBS Browser Source.
Match its width and height to **Program** and leave **Custom CSS** empty. Studio supplies the styling.
Keep the control page running. Choose **Transparent** and check the edges of the hair over a light
and a dark scene. For a color key, choose **Green** and add the OBS **Chroma Key** filter with
its green preset. **Blue** suits a green avatar, but the blue preset of OBS is another blue and can
remove most of the avatar. Set **Key Color Type** to **Custom Color**, the color to `#0000ff` and
**Similarity** to about 200. A thin blue edge can stay. Use **Midnight** for a solid dark background.
The control URL grants control for the session. Keep both URLs private and update OBS after restarting.
The fps control is a target. Use smaller render sizes for slower machines.
Browser throttling of background tabs can affect live output.

For a virtual camera, install NumPy and pyvirtualcam in the Python environment used by Studio and
configure a backend such as v4l2loopback or OBS Virtual Camera. Launch the editor from that environment.

```sh
./out/rust/release/soul2d-editor --studio --virtual-camera --height 1080 --workers 4 model.inx
```

Choose a solid background and select the virtual camera in the receiving app. The camera sends
the latest RGB picture at 30 fps. If the desk updates more slowly, some pictures repeat. After
three seconds without a fresh picture the camera switches to black. Omit `--height 1080` for
960 × 540. Restart Studio to change the camera resolution. To run the host directly, use the same Python.

```sh
python3 -I tools/studio/host.py --core out/rust/release/soul2d-core --virtual-camera model.inx
```

## Broadcast directly

Use a recent desktop Chromium browser. Install FFmpeg with the libx264 and AAC encoders.
Studio sends RTMP and RTMPS through the bundled core on all platforms.
RTMPS checks the server name and certificate against trusted roots on your computer.
If verification fails, check the server address and trusted certificates. Studio keeps
the connection encrypted on retry. The default ports are 443 for RTMPS and 1935 for RTMP.

1. Select a solid background and check the program resolution. Start the microphones that should
   be heard. A broadcast started with no active microphone stays video-only. **Away** leaves
   audio live. Use **Mute mix** for silence.
2. Open **Direct broadcast**. Paste the server address, for example `rtmps://host/live`, and
   the provider's stream key in separate fields. Use RTMPS to protect the key and program in
   transit. Plain RTMP sends both in clear text. Set the video bitrate in kb/s.
   Under **Rate control**, **Variable (limit)** saves bandwidth on scenes with little movement.
   At 1080p Studio uses a faster encoder preset on systems with up to four available logical CPUs.
   Check both the preview and the **Face** and **Body** rates while recording and broadcasting.
   If tracking lags, try 540p for the next broadcast even if the stream is still live.
   Studio uses the video setting as a rate limit over a two-second buffer. Short bursts, audio and
   container data can raise the displayed rate above that value. **Average target** keeps the
   previous, lighter encoder preset and aims for the specified average. Neither mode guarantees
   a constant bitrate. Stop the broadcast to change modes.
3. Click **Start broadcast**. Check the reported send rate and the preview at the destination.
   The rate measures data leaving the sender. Only the receiver can confirm playback.
   **Falling behind** means program data is waiting for the sender. **Stream catch-up** shows a
   temporary rendering limit of 30 fps, or 15 fps if the queue grows. Motion may look less smooth
   in both the recording and the stream. Your settings stay the same. Studio lifts the 15 fps limit
   after three seconds without another large backlog. It resumes your target seven seconds after
   the last warning or when you stop broadcasting.
   If the warning persists, reduce **Model** to 384 px and check the connection. For the next
   broadcast, try a lower video bitrate or 540p.
4. Studio retries a lost connection up to five times. **Stop broadcast** cancels retries and
   clears the key. Unsent audio and pictures can be cut off. At a planned ending, keep the
   closing scene on screen and check that the last words reached the destination before you stop.
   Stopping the microphone alone leaves the broadcast running.
5. You can start and stop local recording independently. With WebCodecs, both outputs use the
   same video encoder at up to 30 fps, even with the desk set to 60 fps. If rendering slows
   down, try a smaller model size. Check both outputs if the browser reports an encoder error.

The OBS browser source remains available throughout. Close the session with **Quit**.

## Record and edit a take

For synchronized audio, use a recent Chromium browser and choose a solid background. WebM uses
opaque video. Use the OBS browser source for transparency. Other browsers may stop the video
early if their recorder falls behind. Test a short recording before a live session.

Studio uses VP9 when the browser confirms support before encoding starts. Otherwise it uses VP8
with WebCodecs. A recording and a broadcast that overlap keep the same codec until both stop.
If your video player cannot open a VP9 recording, try a current browser. Some players show the
dark parts of a VP8 recording too dark.

For one microphone, use a 48 kHz input when available. Studio can keep the microphone’s
capture times with WebCodecs. With multiple microphones or other sample rates, Studio uses
the browser mix. Check a short recording for lip sync after changing devices. Wait until
the meter responds before starting a take that needs sound.

1. Start the microphones you want to record. Check the mix and choose the program resolution.
2. Click **Record WebM**. The status shows the input, elapsed seconds, and bytes written.
   A disconnected named microphone stays silent until you restart it. If you start a video-only
   recording, stop it before you add a microphone.
3. Click **Stop recording**. Keep Studio open until you see the saved frame count and folder.
   Studio waits up to a minute for final confirmation. You can stop the broadcast separately
   while it saves. Use **Download WebM** for another copy.
   Studio saves each recording under `~/Videos/Soul2D`. Use `--recordings PATH` to
   change the parent folder at launch. Interrupted writes leave partial files in that folder.
   To make shorter copies, choose a clip length and click **Save WebM clips**. FFmpeg splits at
   video keyframes and saves the exact cut times in `times.csv`. Allow space for a second copy.
4. Click **Make editable INX**. Audio conversion needs FFmpeg on PATH. Open a new project and
   select **Studio Take** on the timeline. The name has a number if the original already used it.
5. Change the mouth keys. Export the animation to video with the linked audio. Keep the WAV next
   to the project at its original path. If you move it, relink the audio before export.

To send the movement to [Iki](08-iki.md), choose **Make INX and Iki** in step 4.
This writes the editable projects and a separate `.iki` model for each performer and segment.
Recorded keys replace conflicting physics throughout each Iki copy. The INX keeps the rig and
any linked audio. See the adjacent `.iki.report.json` for the motion name and any omissions.

Studio records visible parameter values at presentation time. It makes separate projects for each
performer in segments of up to one minute. Away becomes a neutral pose. The WebM preserves camera
changes, backgrounds, and stage effects. Mixed parameter values become editable keys. Per-vertex
clip offsets appear in the video and remain in their source animation. Studio does not bake them
into the new take. The original projects stay unchanged.

If the model has no camera, Studio creates **Studio program** at the initial framing. It locks the
camera to the original root transform so body movement stays in the shot. Studio keeps any cameras
you have already set up. If a camera in an older take follows the portrait as it tilts, select
**Studio program** in the node tree and turn on **Lock to Root Node** in the inspector. Export
still needs an upright, unmirrored camera.

## External controls and two performers

```sh
./out/rust/release/soul2d-editor --studio --osc-port 39540 first.inx second.inx
```

Choose the performer before changing its source. Use **External tracker** for local UDP signals.
OSC, VMC and the optional phone bridge are described in the [protocol](../../../doc/vtuber-studio-spec.md).
The local receiver is unauthenticated and accepts events from other applications on this computer.
Omit the port if unused. A second performer can play a clip or use a different source.
Choose devices for each performer. **Gamepad** uses the first connected browser controller.
Left stick controls head direction, right stick tilt and gaze, shoulder buttons eyelids and right trigger mouth.

With the control page focused and outside an input, keys **1–5** select neutral, smile, surprise, sad and
wink. **6–8** trigger hearts, confetti and away. A Stream Deck can send these keys or use local events.
Use **Quit** to end the session. Closing a browser tab alone does not stop the host.

## Invite a remote guest

Each person opens their own Studio in a WebRTC browser. The host runs
`soul2d-editor --studio first.inx second.inx`. The guest runs `soul2d-editor --studio guest.inx`.
The host needs a local copy of the model to show as performer 2. Different models can share
movement if you map the same controls on both sides.

1. Open **Remote guest** on both desks. Leave **Connection settings** empty for a direct connection.
   Across networks you may need a STUN server or a TURN relay. Enter the server you trust, for
   example `turn:host:3478`, on each desk. TURN also needs a username and password.
   Use **Relay only via TURN** on both desks to require a relay. Studio does not save these settings.
2. The host clicks **Invite to performer 2** and sends **Copy code** privately to the guest.
   Codes can reveal [network addresses](https://www.rfc-editor.org/rfc/rfc8828.html). Exchange them
   only with a trusted person. Keep the desk URL private and out of recordings.
3. The guest pastes the invitation, clicks **Prepare reply as performer 1** and sends the reply
   back privately. The host pastes it and clicks **Accept reply** within five minutes of inviting.
   If Studio says the invitation is not valid yet or has already expired, check the time on both
   computers. Ask the host for a new invitation once the clocks agree.
   Connecting stops performer 2's local devices, including that performer's microphone.
   If the host's desk still says **Still connecting** after 10 seconds, see
   [If the guest does not connect](#if-the-guest-does-not-connect).
4. The guest checks the host's plans to record or broadcast, then clicks **Share movement**.
   Check **2 · Live** on the host. Only mapped movement and expressions are sent. Camera images,
   audio, models, outfits, props and clip layers stay local. Arrange a separate voice connection.
5. Use **Pause sharing** for a break. **Away** or full clip playback also pauses movement.
   After 450 ms without a fresh pose the receiving model returns to idle. A temporary interruption
   allows up to 15 seconds to reconnect. Use **Revoke invitation** or **Disconnect** to end the
   connection. Start again with a fresh invitation. Local devices stay off until you restart them.

### If the guest does not connect

A direct connection fails when the system keeps a browser off the local network. Check both computers:

- **macOS:** open **System Settings > Privacy & Security > Local Network** and turn on the browser that shows the desk.
- **Studio without a window:** it uses the permission of the app that started it, such as your terminal. Turn on that
  app instead.
- **Different networks:** enter a STUN server or a TURN relay under **Connection settings** on both desks.

Then start again with a fresh invitation. If a direct connection still fails, use a TURN relay.

## Perform with an agent

An AI agent can move the avatar, speak with it, change its looks and record it. It can do this beside you on the desk,
or on its own without a window. You keep the last word.

### Start beside you

Press **VTuber Studio** in the editor. An agent that is connected to this editor can perform on that desk at once.
[Work with an agent and the command line](07-agents-and-command-line.md) shows how to connect one. From a terminal, use:

```sh
./out/rust/release/njc start studio -- "$PWD/model.inx"
```

The desk opens in your browser. The **Agent** panel at its side shows what the agent does.

### Start without a window

```sh
./out/rust/release/njc start studio -- --headless "$PWD/model.inx"
./out/rust/release/njc --kind studio call studio_motion actor:=1 gesture=nod
./out/rust/release/njc --kind studio call studio_picture --save-image now.jpg
./out/rust/release/njc --kind studio stop
```

This needs Chromium or Chrome on the computer. Studio finds an installed one. `SOUL2D_STUDIO_BROWSER` names another
program. An agent that is connected to the editor or to `soul2d-core` does the same with `studio_start`.

To look in, run `./out/rust/release/njc open studio`. It opens the desk in your browser. If your browser is on another
account or program, add `--desk-file desk.txt` after `--headless` instead: Studio writes the private address of the desk
into that new file. The page says **This page only watches**. **Perform here** moves the show to your page.
A running recording is saved first and a broadcast ends.

**If the browser does not start.** Chromium puts itself into a sandbox, a wall between the browser and your computer.
Some Linux systems do not let it build that wall. Studio then stops with `browser_sandbox`. The better way is an AppArmor
profile that allows it for your browser. `SOUL2D_STUDIO_NO_SANDBOX=1` or `--browser-no-sandbox` starts the browser without
the wall. The browser opens only the page of Studio, so the risk is small, but it is your choice.

### The Agent panel

| Control | What it does |
| --- | --- |
| **Off**, **Connected**, **Acting**, **Paused** | Whether an agent is there and whether it moves the avatar now. |
| **Pause agent** or the P key | Takes over at once. The agent's movement and speech end and its waiting commands are dropped. Only you control the desk until you press **Resume agent**. |
| **Let the agent speak** | Appears when the browser holds back sound until you click once on the page. |
| **Agent permissions** | What the agent may do. Recording is on from the start. Camera and microphone, connecting a guest and going live are off. |
| **Agent log** | What the agent did last, and what was refused. |

A pause does not stop a clip, a recording or a broadcast. Those go on until you stop them. The agent can still stop
things, take pictures and choose Away while it is paused. When you press **Away** or mute the sound, the agent cannot undo it.

When the agent needs a permission, the panel shows **The agent asks to …** with an **Allow** button. Clearing a box does
not stop what already runs. Use its own Stop button. You can also decide at the start: `--agent-allow devices,broadcast`
after the `--`, or `SOUL2D_STUDIO_ALLOW=devices` before you start the editor. A Studio without a window opens a camera or
microphone only when you allowed `devices` at the start.

Two more settings help. **Play the agent's voice on these speakers** under **Program audio** lets you hear the speech.
**Idle life** decides when the avatar looks around by itself: **When an agent performs**, **Always** or **Never**.

### Let it go live

Going live makes the avatar public, so it takes two steps from you.

1. Under **Direct broadcast**, enter the server and the stream key and press **Allow agent to use**.
2. Tick **Go live** under **Agent permissions**.

The agent then sees a destination with a name. It never sees the address or the key. The key stays in memory until Studio
ends and is not written to disk. For a Studio without a window, set `SOUL2D_STREAM_SERVER` and `SOUL2D_STREAM_KEY` before
the start and add `--agent-allow broadcast`.

### When the agent leaves

Everything the agent moves ends by itself. The avatar then returns to its source, or idles with blinks and breath. The
show does not stop: Studio, a recording and a broadcast go on. End them on the desk, or with `njc --kind studio stop`; it
saves a running recording first. A Studio that you opened with the editor's button ends with the editor. A Studio without
a window ends after ten minutes in which no agent asked for anything, unless it records or broadcasts or you have its desk
open.

### What the agent works with

The agent finds names with `studio_status`, acts with tools such as `studio_pose`, `studio_motion`, `studio_say` and
`studio_play`, and looks at the result with `studio_picture`. It speaks sound files that it has made itself; Studio has no
voice of its own. [The performance guide for agents](../../../.cursor/skills/operate-soul2d/families/studio.md) and
[the list of tools](../../../doc/studio-api.md) are the pages to give it. An agent over MCP can also read the prompt
`perform-avatar`.
