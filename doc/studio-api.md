# Studio tools

This page is generated from `tools/studio/tools.json`. Do not edit it. Run `python3 tools/gen-studio-api.py`.

These 17 tools perform a live avatar. How to use them together is in
[the performance guide for agents](../.cursor/skills/operate-soul2d/families/studio.md). Routes, tokens and `curl`
examples are in [http-api.md](http-api.md). `soul2d-core` and the editor offer all of them. A VTuber Studio offers all
but `studio_start`.

- [`studio_status`](#studio_status): Studio status
- [`studio_picture`](#studio_picture): Program picture
- [`studio_wait`](#studio_wait): Wait for commands or events
- [`studio_pose`](#studio_pose): Hold a pose
- [`studio_motion`](#studio_motion): Play a movement
- [`studio_say`](#studio_say): Speak
- [`studio_stop`](#studio_stop): Stop movement and speech
- [`studio_play`](#studio_play): Play a look, clip or effect
- [`studio_set`](#studio_set): Change settings
- [`studio_library`](#studio_library): Edit saved looks
- [`studio_profile`](#studio_profile): Save or load a performer
- [`studio_record`](#studio_record): Record and export
- [`studio_broadcast`](#studio_broadcast): Go live or stop
- [`studio_devices`](#studio_devices): Camera and microphone
- [`studio_guest`](#studio_guest): Remote guest
- [`studio_quit`](#studio_quit): End the Studio
- [`studio_start`](#studio_start): Start or join a Studio

## Every acting tool

- The reply is the record of the command: `{id, seq, tool, actor, state, frame, data, notes}`.
- `state` is `queued`, `applied`, `settled`, `ended`, `refused`, `expired`, `replaced`, `cancelled` or `failed`.
- `id`, `wait` and `timeoutMs` are optional. The same `id` with the same arguments acts once.
- An argument that is not in the table of its tool is refused with `invalid_argument`.

## Who may call

| Class | Meaning |
| --- | --- |
| always | Allowed, also while a person has paused the agent. |
| perform | Allowed unless a person has paused the agent. |
| record | Like perform, and needs the grant `record`. It is given unless a person took it away. |
| devices, guest, broadcast | Like perform, and needs the grant of that name. Only a person gives it. |

Nobody undoes an Away or a mute of a person with a tool: that is `held_by_operator`.

## Error codes

| HTTP status | Codes |
| --- | --- |
| 400 | `bad_request`, `invalid_argument`, `unsupported_protocol` |
| 401 | `unauthorized` |
| 403 | `forbidden_origin`, `grant_required`, `person_only`, `paused_by_operator`, `held_by_operator` |
| 404 | `unknown_tool`, `not_found`, `unknown_name`, `unknown_actor` |
| 405 | `method_not_allowed` |
| 408 | `request_timeout` |
| 409 | `id_conflict`, `audio_locked`, `browser_permission`, `unmapped_channels`, `unsupported_gesture`, `guest_controls_pose`, `clip_controls_pose`, `too_many_clips`, `limit_reached`, `file_refused`, `different_model`, `not_ready`, `program_locked`, `already_active`, `not_active`, `dependency_failed`, `render_refused`, `cancelled`, `browser_missing`, `browser_sandbox` |
| 411 | `length_required` |
| 413 | `too_large` |
| 422 | `operation_failed` |
| 429 | `rate_limited` |
| 431 | `headers_too_large` |
| 500 | `internal_error` |
| 503 | `busy`, `desk_offline`, `studio_offline`, `studio_starting`, `studio_closing` |
| 504 | `timeout` |

## studio_status

**Studio status.** Read the live performance: connection, program, performers with their available names and gestures, sound, recording, broadcast, guest, and which grants a person gave. Call it first, and use only names it returns. It never fails when the desk is offline: connected is false. program.slow is there only while the picture runs clearly below its frame rate, and says what to change. The default reply is about 1.5 KB; ask for more with include.

- Class: **always**
- Effect: reads only

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `actor` | one of `1`, `2` |  | Limit the performers in the reply to one, 1 or 2. Default: all. |
| `include` | list of one of `settings`, `library`, `channels`, `values`, `devices`, `takes`, `output`, `log` |  | Extra sections, 1 to 8. |

## studio_picture

**Program picture.** See what the audience sees: one complete program frame with both performers and the background. A performer who is away shows only the away card, and no pose is reported for it. To check a change, pass its command id in after. Sound is not included.

- Class: **always**
- Effect: reads only

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `width` | integer, 320 to 1920 |  | Picture width in pixels, 320 to 1920. Default 640. Height follows at 16:9. |
| `format` | one of `jpeg`, `png` |  | jpeg (default, quality 0.8, no transparency: a transparent program is shown on black) or png (exact, keeps transparency). |
| `after` | string |  | Wait until the command with this id is settled, then take the picture. |
| `afterFrame` | integer, 0 or more |  | Take a frame with a number above this one, 0 or more. |
| `values` | boolean |  | Also return the channel values of each visible performer in that frame. Default false. |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait for after, afterFrame and the picture in milliseconds, 0 to 25000. Default 10000. Then: timeout. |

## studio_wait

**Wait for commands or events.** Block until something happens instead of polling. With ids: until every named command has reached the state in until, or can no longer reach it. Without ids: until at least one event newer than after exists. The reply has commands, events, cursor and timedOut; a timeout is a normal reply. Pass the returned cursor as the next after, so that no event is lost. With ids, events come only if after or kinds is given.

- Class: **always**
- Effect: reads only

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `ids` | list of string |  | Command ids to follow, 1 to 16. |
| `until` | one of `applied`, `settled`, `ended` |  | State to wait for with ids. Default settled. |
| `after` | integer, 0 or more |  | Event cursor, 0 or more. Default: now, so only new events count. |
| `kinds` | list of one of `command`, `notice`, `desk`, `record`, `broadcast`, `device`, `guest`, `camera`, `trigger`, `operator` |  | Event kinds to return, 1 to 10. Default all. |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in milliseconds, 0 to 25000. Default 10000. |

## studio_pose

**Hold a pose.** Hold gaze, head, face or body channels for a while. Give look, values or both; values wins on a channel both name. The pose ends by itself: after holdMs the channels go back to the camera or to idle life (blinks, breath, small gaze changes). Send it again to renew it; there is no jump. A later pose or motion takes over only the channels it names. Picture right and up are positive, as the viewer sees it. L and R follow the rig's parameters: in Soul2D portraits eyeL, browL and mouthLeft are on picture left, while armL, handL and the other limbs are the character's own left, on picture right. Channels the model does not have are skipped and listed in a note; if it has none of them the call is refused with unmapped_channels. Blinking goes on over held eyes. Refused while a full clip plays or a guest moves this performer. Settled after easeMs, ended after holdMs + releaseMs.

- Class: **perform**
- Effect: `session-state`
- Give look, values or both.

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `actor` | one of `1`, `2` | yes | Performer, counted from 1 in studio_status order. |
| `look` | object |  | Look somewhere: the eyes go first and the head follows 80 ms later. {x:0,y:0} looks at the viewer. |
| `look.x` | number, -1 to 1 | yes | -1 picture left to 1 picture right. |
| `look.y` | number, -1 to 1 | yes | -1 down to 1 up. |
| `look.head` | number, 0 to 1 |  | Share of the direction the head follows, 0 eyes only to 1 full. Default 0.35. |
| `values` | object |  | Channel values to hold, as fractions of the model's range from its rest pose. |
| `values.yaw` | number, -1 to 1 |  | Head turn: -1 picture left, 1 picture right |
| `values.pitch` | number, -1 to 1 |  | Head nod: -1 down, 1 up |
| `values.roll` | number, -1 to 1 |  | Head tilt: -1 picture left, 1 picture right |
| `values.gazeX` | number, -1 to 1 |  | Eyes: -1 picture left, 1 picture right |
| `values.gazeY` | number, -1 to 1 |  | Eyes: -1 down, 1 up |
| `values.eyeL` | number, 0 to 1 |  | Left eyelid: 0 closed, 1 open |
| `values.eyeR` | number, 0 to 1 |  | Right eyelid: 0 closed, 1 open |
| `values.browL` | number, -1 to 1 |  | Left brow: -1 lowered, 1 raised |
| `values.browR` | number, -1 to 1 |  | Right brow: -1 lowered, 1 raised |
| `values.mouth` | number, 0 to 1 |  | Jaw: 0 closed, 1 wide open |
| `values.smile` | number, -1 to 1 |  | Mouth corners: -1 frown, 1 smile |
| `values.mouthWidth` | number, -1 to 1 |  | Mouth width: -1 narrow, 1 wide |
| `values.mouthRound` | number, 0 to 1 |  | Lip rounding: 0 none, 1 round |
| `values.cheek` | number, 0 to 1 |  | Blush: 0 none, 1 full |
| `values.mouthLeft` | number, -1 to 1 |  | Left mouth corner: -1 lowered, 1 raised |
| `values.mouthRight` | number, -1 to 1 |  | Right mouth corner: -1 lowered, 1 raised |
| `values.vowelA` | number, 0 to 1 |  | Mouth shape A: 0 none, 1 full |
| `values.vowelI` | number, 0 to 1 |  | Mouth shape I: 0 none, 1 full |
| `values.vowelU` | number, 0 to 1 |  | Mouth shape U: 0 none, 1 full |
| `values.vowelE` | number, 0 to 1 |  | Mouth shape E: 0 none, 1 full |
| `values.vowelO` | number, 0 to 1 |  | Mouth shape O: 0 none, 1 full |
| `values.bodyX` | number, -1 to 1 |  | Torso turn: -1 picture left, 1 picture right |
| `values.bodyY` | number, -1 to 1 |  | Torso: -1 sinks, 1 rises |
| `values.bodyZ` | number, -1 to 1 |  | Torso lean: -1 picture left, 1 picture right |
| `values.breath` | number, 0 to 1 |  | Chest: 0 breathed out, 1 breathed in |
| `values.hair1` | number, -1 to 1 |  | Front hair swing: -1 picture left, 1 picture right |
| `values.hair2` | number, -1 to 1 |  | Back hair swing: -1 picture left, 1 picture right |
| `values.hairLeft` | number, -1 to 1 |  | Left side hair swing: -1 picture left, 1 picture right |
| `values.hairRight` | number, -1 to 1 |  | Right side hair swing: -1 picture left, 1 picture right |
| `values.cloth` | number, -1 to 1 |  | Clothing swing: -1 picture left, 1 picture right |
| `values.handL` | number, 0 to 1 |  | Left hand: 0 closed, 1 spread open |
| `values.handR` | number, 0 to 1 |  | Right hand: 0 closed, 1 spread open |
| `values.handLX` | number, -1 to 1 |  | Left hand place: -1 picture left, 1 picture right |
| `values.handLY` | number, -1 to 1 |  | Left hand place: -1 low, 1 high |
| `values.handRX` | number, -1 to 1 |  | Right hand place: -1 picture left, 1 picture right |
| `values.handRY` | number, -1 to 1 |  | Right hand place: -1 low, 1 high |
| `values.leanX` | number, -1 to 1 |  | Upper body lean: -1 picture left, 1 picture right |
| `values.leanY` | number, -1 to 1 |  | Upper body lean: -1 away from the viewer, 1 toward the viewer |
| `values.hipX` | number, -1 to 1 |  | Hips shift: -1 picture left, 1 picture right |
| `values.hipZ` | number, -1 to 1 |  | Hips tilt: -1 picture left side down, 1 picture right side down |
| `values.shoulderL` | number, -1 to 1 |  | Left shoulder: -1 lowered, 1 raised |
| `values.armL` | number, -1 to 1 |  | Left upper arm: -1 down, 1 raised |
| `values.elbowL` | number, 0 to 1 |  | Left elbow: 0 straight, 1 bent |
| `values.wristL` | number, -1 to 1 |  | Left hand tip: -1 picture left, 1 picture right |
| `values.thumbL` | number, 0 to 1 |  | Left thumb: 0 straight, 1 curled |
| `values.indexL` | number, 0 to 1 |  | Left index finger: 0 straight, 1 curled |
| `values.middleL` | number, 0 to 1 |  | Left middle finger: 0 straight, 1 curled |
| `values.ringL` | number, 0 to 1 |  | Left ring finger: 0 straight, 1 curled |
| `values.littleL` | number, 0 to 1 |  | Left little finger: 0 straight, 1 curled |
| `values.pinchL` | number, 0 to 1 |  | Left thumb and index: 0 apart, 1 touching |
| `values.handLVisible` | number, 0 to 1 |  | Left hand: 0 hidden, 1 shown |
| `values.shoulderR` | number, -1 to 1 |  | Right shoulder: -1 lowered, 1 raised |
| `values.armR` | number, -1 to 1 |  | Right upper arm: -1 down, 1 raised |
| `values.elbowR` | number, 0 to 1 |  | Right elbow: 0 straight, 1 bent |
| `values.wristR` | number, -1 to 1 |  | Right hand tip: -1 picture left, 1 picture right |
| `values.thumbR` | number, 0 to 1 |  | Right thumb: 0 straight, 1 curled |
| `values.indexR` | number, 0 to 1 |  | Right index finger: 0 straight, 1 curled |
| `values.middleR` | number, 0 to 1 |  | Right middle finger: 0 straight, 1 curled |
| `values.ringR` | number, 0 to 1 |  | Right ring finger: 0 straight, 1 curled |
| `values.littleR` | number, 0 to 1 |  | Right little finger: 0 straight, 1 curled |
| `values.pinchR` | number, 0 to 1 |  | Right thumb and index: 0 apart, 1 touching |
| `values.handRVisible` | number, 0 to 1 |  | Right hand: 0 hidden, 1 shown |
| `holdMs` | integer, 50 to 120000 |  | Milliseconds from the start until the release begins, easing in included, 50 to 120000. Default 3000. |
| `easeMs` | integer, 0 to 5000 |  | Milliseconds to blend in from the present pose, 0 to 5000. Default 250. |
| `releaseMs` | integer, 0 to 5000 |  | Milliseconds to blend back to the source or idle life at the end, 0 to 5000. Default 400. |
| `start` | object |  | Schedule on the desk clock, free of network jitter. The command stays queued until then. Default: at once. |
| `start.delayMs` | integer, 0 to 10000 |  | Delay in milliseconds, 0 to 10000. Default 0. |
| `start.after` | string |  | Id of another command to follow. If that one is refused or fails, this one is refused with dependency_failed. |
| `start.at` | one of `start`, `end` |  | Point of the `after` command that delayMs counts from: its start, or its end (default). |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 1000 for applied, else 25000. Then the record as it is, no error. |

## studio_motion

**Play a movement.** Play one timed movement, smooth whatever the network does. Give exactly one of gesture or keys. studio_status lists the gestures this model supports. For keys, t starts at 0 and rises; values use the channels and signs of studio_pose, and each channel eases between the keys that name it. It ends by itself after the last key and releases its channels; keys times repeat may last 120000 ms. Channels it does not name stay free, so a nod works during speech or a held look. Refused while a full clip plays or a guest moves this performer. Settled at the last key, ended after releaseMs.

- Class: **perform**
- Effect: `session-state`
- Give exactly one of gesture and keys.
- strength and speed work only with gesture.
- Key times start at 0 and rise.
- The keys times repeat last at most 120000 ms.

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `actor` | one of `1`, `2` | yes | Performer, counted from 1 in studio_status order. |
| `gesture` | one of `nod`, `shake`, `tilt`, `bow`, `laugh`, `think`, `look_around`, `sway`, `bounce`, `shrug`, `wave` |  | Ready-made movement of 0.7 to 2.8 seconds. nod, shake, tilt, bow, laugh, think, look_around, sway and bounce need head or body channels; shrug needs both shoulders; wave needs an arm or hand. |
| `strength` | number, 0.2 to 1.5 |  | Size of the gesture, 0.2 to 1.5. Default 1. Only with gesture. |
| `speed` | number, 0.5 to 2 |  | Speed of the gesture, 0.5 half to 2 double. Default 1. Only with gesture. |
| `keys` | list |  | Your own movement, 1 to 256 keys in rising time. |
| `keys[].t` | integer, 0 to 120000 | yes | Milliseconds from the start, 0 to 120000. The first key is 0. |
| `keys[].values` | object | yes | Channels at this time, as in studio_pose. Those of -1 to 1 are positive for picture right, up, raised, wide and smile. Those of 0 to 1 are 1 for open, bent, curled, touching and shown. |
| `keys[].values.<name>` | number |  | The same names as in `values`. |
| `keys[].ease` | one of `smooth`, `linear`, `hold` |  | How to arrive at this key from the one before: smooth (default), linear, or hold = jump at this key. |
| `repeat` | integer, 1 to 20 |  | Times to play it, 1 to 20. Default 1. |
| `easeMs` | integer, 0 to 5000 |  | Milliseconds to blend in from the present pose, 0 to 5000. Default 150. |
| `releaseMs` | integer, 0 to 5000 |  | Milliseconds to blend back to the source or idle life at the end, 0 to 5000. Default 400. |
| `start` | object |  | Schedule on the desk clock, free of network jitter. The command stays queued until then. Default: at once. |
| `start.delayMs` | integer, 0 to 10000 |  | Delay in milliseconds, 0 to 10000. Default 0. |
| `start.after` | string |  | Id of another command to follow. If that one is refused or fails, this one is refused with dependency_failed. |
| `start.at` | one of `start`, `end` |  | Point of the `after` command that delayMs counts from: its start, or its end (default). |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 1000 for applied, else 25000. Then the record as it is, no error. |

## studio_say

**Speak.** Play speech through the avatar: the sound goes into the program mix, recording and broadcast, and the mouth follows it. Give wav, cues or both. With wav alone the mouth follows the vowels heard. With both, the cues drive the mouth. With cues alone the mouth moves in silence. There is no text to speech here: make the WAV first. A new say replaces the one that is playing on this performer; to queue sentences, pass the id of the one before in start.after, and send it before that one ends for no gap. data.audible is false if the mix is muted or at volume 0. audio_locked means the person must click once on the desk. Settled when the sound starts, ended when it is over. Combine it with studio_pose and studio_motion.

- Class: **perform**
- Effect: `session-state`
- Give wav, cues or both.
- gain works only with wav.
- Cue times rise.

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `actor` | one of `1`, `2` | yes | Performer, counted from 1 in studio_status order. |
| `wav` | string |  | Absolute path on the Studio's computer of a WAV file: PCM or float, 1 or 2 channels, 8 to 96 kHz, at most 64 MiB and 300 s. |
| `cues` | list |  | Mouth shapes in rising time, 1 to 2000. Each holds until the next. End with N; without wav, speech ends at the last cue. |
| `cues[].t` | integer, 0 to 300000 | yes | Milliseconds from the start of the speech, 0 to 300000. |
| `cues[].vowel` | one of `A`, `I`, `U`, `E`, `O`, `N` |  | Mouth shape. N closes the mouth. Default N. |
| `cues[].level` | number, 0 to 1 |  | Mouth opening, 0 to 1. Default 1. |
| `gain` | number, 0 to 2 |  | Loudness of this speech, 0 silent, 1 as recorded (default), 2 double. Only with wav. |
| `start` | object |  | Schedule on the desk clock, free of network jitter. The command stays queued until then. Default: at once. |
| `start.delayMs` | integer, 0 to 10000 |  | Delay in milliseconds, 0 to 10000. Default 0. |
| `start.after` | string |  | Id of another command to follow. If that one is refused or fails, this one is refused with dependency_failed. |
| `start.at` | one of `start`, `end` |  | Point of the `after` command that delayMs counts from: its start, or its end (default). |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 1000 for applied, else 25000. Then the record as it is, no error. |

## studio_stop

**Stop movement and speech.** Fade out what is playing. all (default) releases poses and motions, ends speech, fades layered clips, ends effects, sets the expression to neutral, and leaves a full clip for the source that ran before it. It also cancels commands that wait for their start. It never changes the source, Away, the outfit, devices, a recording or a broadcast. Always allowed, also while a person has paused you.

- Class: **always**
- Effect: `session-state`
- name works only with scope clips.
- name works only with scope clips.

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `actor` | one of `1`, `2` |  | Performer, 1 or 2. Default: all. |
| `scope` | one of `all`, `pose`, `motion`, `say`, `clips`, `effects` |  | What to stop. pose, motion, say: that part of your movement. clips: layered clips and a full clip. effects: hearts and confetti. Default all. |
| `name` | string |  | One layered clip to stop, 1 to 48 characters. Only with scope clips. Default: every clip. |
| `fadeMs` | integer, 0 to 3000 |  | Fade in milliseconds, 0 to 3000. Default 250. Layered clips use their own fade. |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 1000 for applied, else 25000. Then the record as it is, no error. |

## studio_play

**Play a look, clip or effect.** Use what the performer has saved. Names come from studio_status and must match exactly. expression stays until another one, neutral or studio_stop. clip turns the whole performer over to an animation that loops until studio_stop; pose, motion and say are refused meanwhile, and an expression or a mix ends it. mix layers a saved clip over live movement and ends by itself unless it was saved as a loop; at most four play at once. outfit stays; Original is the model as drawn. prop needs shown. heart and confetti last 2.4 seconds. away hides the performer behind a card and return brings it back, but not if a person chose Away. pause and resume hold a full clip. stop equals studio_stop with scope all. cue1 to cue16 and the hand names fire what is linked to that trigger; data.destination says what it did.

- Class: **perform**; `action` `away`, `action` `stop`: **always**
- Effect: `session-state`
- This action needs a name from studio_status.
- This action takes no name.
- prop needs shown.
- shown works only with prop.

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `actor` | one of `1`, `2` | yes | Performer, counted from 1 in studio_status order. |
| `action` | one of `expression`, `clip`, `mix`, `outfit`, `prop`, `heart`, `confetti`, `away`, `return`, `pause`, `resume`, `stop`, `cue1`, `cue2`, `cue3`, `cue4`, `cue5`, `cue6`, `cue7`, `cue8`, `cue9`, `cue10`, `cue11`, `cue12`, `cue13`, `cue14`, `cue15`, `cue16`, `openL`, `fistL`, `peaceL`, `pointL`, `pinchL`, `openR`, `fistR`, `peaceR`, `pointR`, `pinchR` | yes | What to play. expression, clip, mix and outfit need name; prop needs name and shown. |
| `name` | string |  | Exact name from studio_status, 1 to 256 characters. |
| `shown` | boolean |  | For prop: true shows it, false hides it. |
| `start` | object |  | Schedule on the desk clock, free of network jitter. The command stays queued until then. Default: at once. |
| `start.delayMs` | integer, 0 to 10000 |  | Delay in milliseconds, 0 to 10000. Default 0. |
| `start.after` | string |  | Id of another command to follow. If that one is refused or fails, this one is refused with dependency_failed. |
| `start.at` | one of `start`, `end` |  | Point of the `after` command that delayMs counts from: its start, or its end (default). |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 1000 for applied, else 25000. Then the record as it is, no error. |

## studio_set

**Change settings.** Change any settings in one patch: program picture, sound, source, framing, motion, lip sync, hair and mapping. Only what you name changes. Everything is checked first: if one part is wrong, nothing changes. studio_status with include settings returns the same shape. program and audio are shared; every other part needs actor. Muting or lowering the sound is always allowed. Making a silent mix audible again needs the devices grant while a microphone is live. While a person holds the mute, neither unmuting nor a higher volume is accepted. The height is locked during a recording, a broadcast and with the virtual camera. Settled when a frame with the change is painted.

- Class: **perform**; muting or lowering the sound: **always**; making a silent mix audible while a microphone is live: **devices**
- Effect: `session-state`
- Name at least one setting.
- Everything except program and audio needs actor.
- Give calibrate or voice, not both.

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `actor` | one of `1`, `2` |  | Performer, 1 or 2. Required for every part except program and audio. |
| `program` | object |  | The picture the audience gets. |
| `program.background` | one of `alpha`, `green`, `blue`, `dark` |  | alpha is transparent, for OBS. green and blue are for keying. dark is midnight blue. |
| `program.height` | one of `540`, `1080` |  | Program height in pixels. The width is 960 or 1920. |
| `program.size` | one of `256`, `384`, `512`, `704`, `960`, `1080` |  | Square the model is drawn in, in pixels. Larger is sharper and slower. |
| `program.fps` | one of `15`, `30`, `60` |  | Target frames per second. |
| `audio` | object |  | Program sound: voices and microphones together. |
| `audio.volume` | number, 0 to 2 |  | 0 silent, 1 as recorded, 2 double. |
| `audio.muted` | boolean |  | true silences the program. The mouth still moves. |
| `audio.monitor` | boolean |  | true also plays your speech on the Studio computer's speakers, for OBS desktop capture. Start value false. |
| `source` | one of `idle`, `demo`, `external`, `pad`, `device` |  | What moves the performer when you do not. idle: idle life. demo: a test movement. external: the local OSC or JSON tracker. pad: a gamepad. device: camera or microphone, already started with studio_devices. A clip starts with studio_play. |
| `neutral` | one of `set`, `clear` |  | set takes the tracked pose of this moment as straight ahead. clear forgets it. |
| `framing` | object |  | Crop of this performer. |
| `framing.zoom` | number, 0.75 to 5 |  | 0.75 small to 5 close-up. 1 shows the whole model. |
| `framing.offset` | number, -1 to 1 |  | -1 to 1. Positive moves the avatar up in the picture, so lower parts show. |
| `motion` | object |  | How the source moves the model. |
| `motion.gain` | number, 0.25 to 3 |  | Sensitivity to the source, 0.25 to 3. Does not scale your poses. |
| `motion.smoothing` | number, 0 to 0.35 |  | Filter in seconds, 0 to 0.35. Higher is calmer and later. |
| `motion.prediction` | number, 0 to 0.08 |  | Lead in seconds, 0 to 0.08. |
| `motion.blink` | boolean |  | Blink automatically. |
| `motion.spring` | boolean |  | Hair and clothing swing with the movement. |
| `motion.life` | one of `auto`, `on`, `off` |  | Small idle head and gaze movement. auto: on when nothing tracks and an agent performs. |
| `speech` | object |  | Lip sync from the microphone. studio_say does not need it. |
| `speech.driver` | one of `level`, `vowels`, `face` |  | What opens the mouth: microphone loudness, microphone vowels, or the tracked face. |
| `speech.gain` | number, 1 to 50 |  | Lip sensitivity, 1 to 50. |
| `speech.calibrate` | one of `silence`, `voice`, `A`, `I`, `U`, `E`, `O` |  | Measure the live microphone now: silence, a normal voice, or one held vowel. |
| `speech.voice` | object or null |  | Lip sync voice profile, as studio_status returns it. null restores the default. |
| `speech.voice.version` | one of `1` | yes | Format, always 1. |
| `speech.voice.gate` | number, 0.001 to 0.2 | yes | Loudness (RMS) that counts as silence, 0.001 to 0.2. |
| `speech.voice.voice` | number, 0.004 to 1 | yes | Loudness (RMS) of normal speech, up to 1. At least gate + 0.003. |
| `speech.voice.vowels` | object | yes | Learned vowels. Leave out those not learned. |
| `speech.voice.vowels.A` | list of number, 0 to 1 |  | Learned spectrum of A, 19 values of 0 to 1. |
| `speech.voice.vowels.I` | list of number, 0 to 1 |  | Learned spectrum of I, 19 values of 0 to 1. |
| `speech.voice.vowels.U` | list of number, 0 to 1 |  | Learned spectrum of U, 19 values of 0 to 1. |
| `speech.voice.vowels.E` | list of number, 0 to 1 |  | Learned spectrum of E, 19 values of 0 to 1. |
| `speech.voice.vowels.O` | list of number, 0 to 1 |  | Learned spectrum of O, 19 values of 0 to 1. |
| `presetFade` | number, 0 to 3 |  | Fade of the built-in expressions in seconds, 0 to 3. |
| `strands` | object |  | Swing of hair and clothing. source is head or body movement, one head axis, or another strand. |
| `strands.hair1` | object or null |  | Front hair. null: default. |
| `strands.hair1.source` | one of `head`, `body`, `yaw`, `pitch`, `roll` |  | Movement it follows. |
| `strands.hair1.frequency` | number, 0.5 to 4 |  | Hertz, 0.5 slow to 4 fast. |
| `strands.hair1.damping` | number, 0.2 to 1.5 |  | 0.2 swings long to 1.5 stops at once. |
| `strands.hair1.strength` | number, -2 to 2 |  | Amount, -2 to 2. Negative is reversed. |
| `strands.hair2` | object or null |  | Back hair. null: default. |
| `strands.hair2.source` | one of `head`, `body`, `yaw`, `pitch`, `roll`, `hair1` |  | Movement it follows. |
| `strands.hair2.frequency` | number, 0.5 to 4 |  | Hertz, 0.5 slow to 4 fast. |
| `strands.hair2.damping` | number, 0.2 to 1.5 |  | 0.2 swings long to 1.5 stops at once. |
| `strands.hair2.strength` | number, -2 to 2 |  | Amount, -2 to 2. Negative is reversed. |
| `strands.hairLeft` | object or null |  | Left side hair. null: default. |
| `strands.hairLeft.source` | one of `head`, `body`, `yaw`, `pitch`, `roll`, `hair1`, `hair2` |  | Movement it follows. |
| `strands.hairLeft.frequency` | number, 0.5 to 4 |  | Hertz, 0.5 slow to 4 fast. |
| `strands.hairLeft.damping` | number, 0.2 to 1.5 |  | 0.2 swings long to 1.5 stops at once. |
| `strands.hairLeft.strength` | number, -2 to 2 |  | Amount, -2 to 2. Negative is reversed. |
| `strands.hairRight` | object or null |  | Right side hair. null: default. |
| `strands.hairRight.source` | one of `head`, `body`, `yaw`, `pitch`, `roll`, `hair1`, `hair2`, `hairLeft` |  | Movement it follows. |
| `strands.hairRight.frequency` | number, 0.5 to 4 |  | Hertz, 0.5 slow to 4 fast. |
| `strands.hairRight.damping` | number, 0.2 to 1.5 |  | 0.2 swings long to 1.5 stops at once. |
| `strands.hairRight.strength` | number, -2 to 2 |  | Amount, -2 to 2. Negative is reversed. |
| `strands.cloth` | object or null |  | Clothing. null: default. |
| `strands.cloth.source` | one of `head`, `body`, `yaw`, `pitch`, `roll`, `hair1`, `hair2`, `hairLeft`, `hairRight` |  | Movement it follows. |
| `strands.cloth.frequency` | number, 0.5 to 4 |  | Hertz, 0.5 slow to 4 fast. |
| `strands.cloth.damping` | number, 0.2 to 1.5 |  | 0.2 swings long to 1.5 stops at once. |
| `strands.cloth.strength` | number, -2 to 2 |  | Amount, -2 to 2. Negative is reversed. |
| `mapping` | list |  | Which model axis a channel moves, 1 to 62 changes in order. An axis follows one channel, so an axis in use moves to the new one and data.moved says from where. |
| `mapping[].channel` | one of `yaw`, `pitch`, `roll`, `gazeX`, `gazeY`, `eyeL`, `eyeR`, `browL`, `browR`, `mouth`, `smile`, `mouthWidth`, `mouthRound`, `cheek`, `mouthLeft`, `mouthRight`, `vowelA`, `vowelI`, `vowelU`, `vowelE`, `vowelO`, `bodyX`, `bodyY`, `bodyZ`, `breath`, `hair1`, `hair2`, `hairLeft`, `hairRight`, `cloth`, `handL`, `handR`, `handLX`, `handLY`, `handRX`, `handRY`, `leanX`, `leanY`, `hipX`, `hipZ`, `shoulderL`, `armL`, `elbowL`, `wristL`, `thumbL`, `indexL`, `middleL`, `ringL`, `littleL`, `pinchL`, `handLVisible`, `shoulderR`, `armR`, `elbowR`, `wristR`, `thumbR`, `indexR`, `middleR`, `ringR`, `littleR`, `pinchR`, `handRVisible` | yes | Channel of studio_pose. |
| `mapping[].axis` | string | yes | Axis "<parameter id>:<0 or 1>" from include library, or "" for none. |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 1000 for applied, else 25000. Then the record as it is, no error. |

## studio_library

**Edit saved looks.** Save or delete expressions, layered clips (mix), outfits, props and triggers. save creates an entry, or changes the one with that name: fields you leave out keep their value. Nothing is played or worn; use studio_play. rename keeps the place in the list and the triggers that point to it. Get axes, clips and part ids from studio_status with include library. Limits per performer: 16 expressions, 16 mixes, 16 outfits, 8 props. Looks live until the Studio ends; keep them with studio_profile. Deleting cannot be undone.

- Class: **perform**
- Effect: `session-state`, may replace or end something for good
- save needs item, rename or both.
- delete takes only kind and name.
- A trigger cannot be renamed.
- Use cue1 to cue16 or a hand trigger.
- An expression has values, fade and mode.
- A mix has clip, weight, loop, fade, mode, targets and nodes.
- An outfit has visibility.
- A prop has png, node, x, y, size, angle, opacity, behind, shown and position.
- A trigger has destination.

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `actor` | one of `1`, `2` | yes | Performer, counted from 1 in studio_status order. |
| `kind` | one of `expression`, `mix`, `outfit`, `prop`, `trigger` | yes | What to edit. |
| `operation` | one of `save`, `delete` | yes | save creates or changes. delete removes; for a trigger it removes the link. |
| `name` | string | yes | Name, 1 to 48 characters without slashes or outer spaces. Not a built-in one: neutral, smile, surprise, sad, wink, heart, confetti, away, return, stop, Original. For trigger: cue1 to cue16, or openL, fistL, peaceL, pointL, pinchL and the same with R. |
| `rename` | string |  | New name for an existing entry, same rules as name. |
| `item` | object |  | The content. Each field says which kind it belongs to; others are refused. |
| `item.values` | object |  | expression, required when new: 1 to 64 values by axis "<parameter id>:<0 or 1>", in the parameter's own units and range. Leave mouth axes out for live speech. |
| `item.fade` | number, 0 to 3 |  | expression, mix: fade in seconds, 0 to 3. New ones use presetFade. |
| `item.mode` | one of `replace`, `add` |  | expression, mix: replace goes to the value (default), add adds its difference from rest. |
| `item.clip` | string |  | mix, required when new: name of the model's clip, 1 to 256 characters. |
| `item.weight` | number, 0.01 to 1 |  | mix: strength, 0.01 to 1. Default 1. |
| `item.loop` | boolean |  | mix: true repeats until stopped. Default false. |
| `item.targets` | list of string |  | mix: axes the clip may move, 0 to 256, and 1 to 256 together with nodes. A new mix or a new clip without targets and nodes gets all except mapped eyes and mouth; with only one of them the other is empty. |
| `item.nodes` | list of integer, 0 to 4294967295 |  | mix: parts whose shape the clip may change, 0 to 256. |
| `item.visibility` | object |  | outfit, required when new: part id to true (show) or false (hide), 1 to 256. A hidden parent hides its children. |
| `item.png` | string |  | prop, required when new: absolute path on the Studio's computer of a PNG, at most 6 MiB and 1024 by 1024 pixels. |
| `item.node` | integer or null, 0 to 4294967295 |  | prop: part id it follows, or null for the picture frame (default). |
| `item.x` | number, -1.5 to 1.5 |  | prop: across, -1.5 to 1.5 model widths. Positive is picture right. Default 0. |
| `item.y` | number, -1.5 to 1.5 |  | prop: down, -1.5 to 1.5 model heights. Positive is DOWN, unlike channels. Default 0. |
| `item.size` | number, 0.01 to 1.5 |  | prop: 0.01 to 1.5 of the model frame. Default 0.22. |
| `item.angle` | number, -180 to 180 |  | prop: degrees clockwise, -180 to 180. Default 0. |
| `item.opacity` | number, 0 to 1 |  | prop: 0 invisible to 1 solid. Default 1. |
| `item.behind` | boolean |  | prop: true draws it behind the model. Default false. |
| `item.shown` | boolean |  | prop: visible now. A new prop starts visible. |
| `item.position` | integer, 0 to 7 |  | prop: drawing order, 0 back to 7 front. |
| `item.destination` | string |  | trigger, required: what it does. expression/NAME, mix/NAME, outfit/NAME, prop/NAME (toggles), stop (layered clips), reset (Original outfit), heart, confetti, or away (toggles). |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 1000 for applied, else 25000. Then the record as it is, no error. |

## studio_profile

**Save or load a performer.** Keep a performer's mapping, settings and looks in one file, pictures included. save writes a NEW .json file and never overwrites; it goes into the recordings folder, a folder of the models or one a person allowed. load replaces all settings and looks of the performer at once, or changes nothing if the file is wrong. A model that was edited since still fits if it has every parameter, part and clip the profile uses, with the same ranges: then data.modelChanged is true. Otherwise different_model says what is missing. Loading never starts a camera, microphone or broadcast.

- Class: **perform**
- Effect: `file-write`, may replace or end something for good

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `actor` | one of `1`, `2` | yes | Performer, counted from 1 in studio_status order. |
| `operation` | one of `save`, `load` | yes | save to a new file, or load one. |
| `path` | string | yes | Absolute path on the Studio's computer, ending in .json, 6 to 4096 characters. save: a new file in an existing folder that is allowed. load: at most 48 MiB. |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 1000 for applied, else 25000. Then the record as it is, no error. |

## studio_record

**Record and export.** Record the program with sound and editable motion. Files go only into new folders under the recordings folder. start settles on the first frame. Call stop with wait settled to get directory, frames, bytes and seconds once saved. export_inx writes editable projects. export_iki also writes Iki copies and .iki.report.json files, returning the .iki paths in files. Recorded keys replace conflicting physics throughout each copy. Audio stays with INX. export_clips splits the WebM. Follow long exports with studio_wait. start and exports need the record grant. stop is always allowed and returns not_active if nothing is recording.

- Class: **record**; `operation` `stop`: **always**
- Effect: `file-write`
- audio works only with start.
- minutes works only with export_clips.
- take works only with the exports.

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `operation` | one of `start`, `stop`, `export_inx`, `export_iki`, `export_clips` | yes | What to do. |
| `audio` | boolean |  | start: include the program sound, also of speech that comes later. Default true. |
| `minutes` | one of `1`, `5`, `15`, `30` |  | export_clips: length of each piece in minutes. Default 5. |
| `take` | string |  | Exports: folder name of a take from studio_status include takes. Default: the last take of this Studio. |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 1000 for applied, else 25000. Then the record as it is, no error. |

## studio_broadcast

**Go live or stop.** Send the program to a stream server that a person prepared. You name the destination; you never see its address or key. start needs the broadcast grant and makes the avatar public, so do it only when asked. It is settled when the stream is live. A lost connection is retried five times and reported as events. Check studio_status for the state. stop is always allowed, and not_active without a broadcast.

- Class: **broadcast**; `operation` `stop`: **always**
- Effect: `session-state`
- stop takes no settings.

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `operation` | one of `start`, `stop` | yes | start goes live, stop ends the stream. |
| `destination` | one of `desk`, `env` |  | start: desk is the one the person armed on the desk, env the one from the host's environment. Default: the only one ready. studio_status lists them. |
| `bitrateKbps` | integer, 400 to 16000 |  | start: video limit in kilobits per second, 400 to 16000. Default 3200. |
| `rateControl` | one of `capped`, `average` |  | start: capped varies below the limit (default), average aims at it. |
| `audio` | boolean |  | start: include the program sound. Default true. |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 1000 for applied, else 25000. Then the record as it is, no error. |

## studio_devices

**Camera and microphone.** Use the camera and microphone of the Studio's computer to move a performer. This captures the person there, so list and start need the devices grant, and a visible browser also asks the person. start switches the performer's source to device and is settled when the input is live. stop is always allowed. You can perform without any device.

- Class: **devices**; `operation` `stop`: **always**
- Effect: `session-state`
- start needs actor.
- start needs camera or microphone true.
- Only start takes inputs.
- list takes no actor.
- body needs camera true.
- cameraId needs camera true.
- microphoneId needs microphone true.

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `actor` | one of `1`, `2` |  | Performer, 1 or 2. Required for start. stop without it stops all. |
| `operation` | one of `list`, `start`, `stop` | yes | list the inputs, start or stop them. |
| `camera` | boolean |  | start: track the face. Default false. |
| `body` | boolean |  | start: also track body and fingers. Needs camera. Default false. |
| `microphone` | boolean |  | start: use the microphone. It is heard in the program. Default false. |
| `cameraId` | string |  | start: camera id from list, 1 to 256 characters. Default: the system's. |
| `microphoneId` | string |  | start: microphone id from list, 1 to 256 characters. Default: the system's. |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 1000 for applied, else 25000. Then the record as it is, no error. |

## studio_guest

**Remote guest.** Connect two Studios so that a guest's movement drives performer 2 here, or your performer 1 drives one there. Only movement is sent. Host: invite, give data.code to the guest, then accept the guest's reply. Guest: join with the invitation, return data.code, then share. Codes expire after five minutes, show network addresses and appear only in that reply: pass them on privately and call with wait settled. invite, join, accept and share need the guest grant. share is refused with person_only while a person's movement drives performer 1: camera, microphone, tracker or gamepad. pause and disconnect are always allowed.

- Class: **guest**; `operation` `pause`, `operation` `disconnect`: **always**
- Effect: `session-state`
- join and accept need code.
- Only join and accept take a code.

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `operation` | one of `invite`, `join`, `accept`, `share`, `pause`, `disconnect` | yes | invite: make an invitation, needs two performers. join: answer one. accept: finish with the guest's reply. share, pause: start or stop sending performer 1. disconnect: end it. |
| `code` | string |  | join: the invitation. accept: the guest's reply. The whole text, 1 to 32768 characters. |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 1000 for applied, else 25000. Then the record as it is, no error. |

## studio_quit

**End the Studio.** End the performance and the Studio for everybody, the person at the desk included. A running recording is saved first and a broadcast ends. The reply comes before the Studio exits, which takes 17 seconds at most, or 47 while an export runs; new commands are refused with studio_closing. To stop only your movement use studio_stop.

- Class: **perform**
- Effect: `application-lifecycle`, may replace or end something for good

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `finish` | boolean |  | true (default) saves a running recording. false abandons it and keeps the partial files. |
| `id` | string |  | Retry key, 1 to 64 of A-Z a-z 0-9 . _ : - . The same id with the same arguments acts once. |
| `wait` | one of `none`, `applied`, `settled`, `ended` |  | Reply when it is executed (applied, default), visibly complete (settled), over (ended), or at once (none). |
| `timeoutMs` | integer, 0 to 25000 |  | Longest wait in ms, 0 to 25000. Default 25000. Then the record as it is, no error. |

## studio_start

**Start or join a Studio.** Start the live Studio with one or two saved models, or join one that runs. Afterwards the other studio_ tools work on this connection. It returns {state,port,pid,grants}: ready, or starting if it needs longer; then call studio_status until connected is true. A headless Studio ends with this host, with its recording saved; one with a person at its desk goes on unless exitWithClient is true. openDesk is the command that shows a person the desk of a headless one. Only one per host: a second start is already_active, or starting while the first still starts. After studio_quit it waits for the former one to end.

- Class: **perform**
- Effect: `application-lifecycle`
- Only in: `core`, `editor`
- attach takes no other argument.
- More than one worker needs a single model.

| Argument | Type | Required | Meaning |
| --- | --- | --- | --- |
| `models` | list of string |  | One or two absolute paths of .inx, .inp or self-contained .iki files, performer 1 first. The editor defaults to the saved INX or INP document. |
| `headless` | boolean |  | true (default) runs without a window. false opens the desk in the person's browser. |
| `height` | one of `540`, `1080` |  | Program height in pixels. Default 540. |
| `workers` | integer, 1 to 4 |  | Render processes, 1 to 4. Default without a window and with one model: half the processors, at most 4. Otherwise 1. More than 1 needs one model. |
| `recordings` | string |  | Absolute folder for recordings, made if missing. Default: Videos/Soul2D in the home folder. |
| `assets` | string |  | Absolute folder with the face and hand tracking files. Needed only for the camera. |
| `oscPort` | integer, 1024 to 65535 |  | Local UDP port for an external tracker, 1024 to 65535. Default: none. |
| `virtualCamera` | boolean |  | true also feeds the system's virtual camera. Locks the height. Default false. |
| `grants` | list of one of `record`, `devices`, `guest`, `broadcast` |  | Limit your grants to these. Default: record, and what the person added in SOUL2D_STUDIO_ALLOW. Others are refused with grant_required. |
| `attach` | integer, 1 to 65535 |  | Port of a running Studio to join, 1 to 65535. Give nothing else with it. |
| `exitWithClient` | boolean |  | true ends the Studio, recording saved, when this host ends. Default false. |
