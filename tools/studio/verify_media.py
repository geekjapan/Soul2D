"""Measure the offset of matching flash and tone onsets in a real Studio recording."""
import argparse
import array
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
SAMPLE_RATE = 48000

SOURCE = """
window.fixture={start:0,events:[],pulses:[]}
const original=navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices)
navigator.mediaDevices.getUserMedia=async options=>{
    const media=options.video?await original({...options,audio:false}):new MediaStream()
    if (options.audio) {
        const ctx=new AudioContext({sampleRate:48000})
        const dest=ctx.createMediaStreamDestination()
        const wave=ctx.createOscillator()
        const gate=ctx.createGain()
        gate.gain.value=0
        wave.frequency.value=880
        wave.connect(gate)
        gate.connect(dest)
        wave.start()
        await ctx.resume()
        const track=dest.stream.getAudioTracks()[0]
        // Present the oscillator as the requested test device instead of a Web Audio UUID.
        const deviceId=options.audio.deviceId?.exact
        if (deviceId) {
            const settings=track.getSettings.bind(track)
            track.getSettings=()=>({...settings(),deviceId})
        }
        media.addTrack(track)
        Object.assign(fixture,{ctx,gate})
    }
    return media
}
"""

TRACKING = """
async drop=>{
    const {Capture}=await import('/camera.js')
    const read=Capture.prototype.read
    const stats={sent:0,replies:0,used:0,withheld:false,recovered_ms:null}
    let last=0,stamp=-Infinity,gap=0,stalled=0,camera,seen=0,missed=0
    const pictures=()=>camera?.srcObject?.getVideoTracks()[0]?.stats?.totalFrames
        ??camera?.getVideoPlaybackQuality?.().totalVideoFrames??0
    Capture.prototype.read=function(){
        const sample=read.call(this)
        camera=this.video
        if (!fixture.start) seen=pictures()
        // Observe new poses actually read by the desk, including gaps across interval boundaries.
        if (fixture.start && this.face.stamp>=fixture.start && this.face.stamp>stamp && Number.isFinite(sample.yaw)) {
            const now=performance.now()
            stamp=this.face.stamp
            stats.used++
            gap=Math.max(gap,now-(last||fixture.start))
            last=now
            missed=Math.max(missed,pictures()-seen)
            seen=pictures()
            if (stats.withheld && stats.recovered_ms===null) stats.recovered_ms=now-stalled
        }
        return sample
    }
    window.Worker=class extends Worker {
        constructor(url,...args) {
            super(url,...args)
            this.addEventListener('message',event=>{
                const {data}=event
                if (!fixture.start || data?.group!=='face' || !(data.t>=fixture.start)) return
                stats.replies++
                if (drop && !stats.withheld && data.t>=fixture.start+1000) {
                    event.stopImmediatePropagation()
                    stats.withheld=true
                    stalled=performance.now()
                }
            })
        }
        postMessage(data,...args) {
            if (data?.init) this.group=data.group
            if (fixture.start && this.group==='face' && data?.image && data.t>=fixture.start) stats.sent++
            return super.postMessage(data,...args)
        }
    }
    fixture.tracking=()=>{
        const track=camera?.srcObject?.getVideoTracks()[0]
        const input=track?.stats
        return {...stats,source_frames:input?.totalFrames,delivered_frames:input?.deliveredFrames,
            camera_muted:track?.muted,paused:camera?.paused,
            video_frames:camera?.getVideoPlaybackQuality?.().totalVideoFrames,
            max_gap_pictures:Math.max(missed,pictures()-seen),
            max_gap_ms:Math.max(gap,performance.now()-(last||fixture.start))}
    }
}
"""


BODY_TRACKING = """
async ()=>{
    const {Capture}=await import('/camera.js')
    const {Motion}=await import('/motion.js')
    const read=Capture.prototype.read, sample=Motion.prototype.sample
    const stamps=new WeakMap()
    const latest={shoulder:null,hand:null}
    const valid=value=>Number.isFinite(value) && Math.abs(value)<=1
    Capture.prototype.read=function(){
        const raw=read.call(this)
        if (fixture.start && this.body.stamp>=fixture.start) stamps.set(raw,this.body.stamp)
        return raw
    }
    // Match the exact camera sample passed by the desk into motion processing.
    Motion.prototype.sample=function(t,raw,settings){
        const pose=sample.call(this,t,raw,settings)
        const stamp=stamps.get(raw)
        if (!Number.isFinite(stamp)) return pose
        const sample_ms=stamp-fixture.start, used_ms=performance.now()-fixture.start
        if (sample_ms<0 || used_ms<sample_ms) return pose
        const record=(group,channels)=>{
            const prev=latest[group]
            if (prev && prev.sample_ms>=sample_ms) return
            const values=Object.fromEntries(channels.map(key=>[key,raw[key]]))
            const motion=Object.fromEntries(channels.map(key=>[key,pose[key]]))
            latest[group]={sample_ms,used_ms,values,motion,count:(prev?.count??0)+1}
        }
        for (const side of ['L','R']) {
            const shoulder='shoulder'+side
            if (valid(raw[shoulder]) && valid(pose[shoulder])) record('shoulder',[shoulder])
            const hand='hand'+side
            const channels=[hand+'Visible',hand+'X',hand+'Y']
            if (raw[channels[0]]===1 && pose[channels[0]]>0 &&
                channels.every(key=>valid(raw[key]) && valid(pose[key]))) {
                record('hand',channels)
            }
        }
        return pose
    }
    fixture.bodyTracking=()=>latest
}
"""

MARKERS = """
async pulses=>{
    const {Recorder}=await import('/media.js')
    const frame=Recorder.prototype.frame
    let recording=null,previous=null,longest=null
    Recorder.prototype.frame=function(seq) {
        // display() calls frame() after painting, even when there is no recording.
        if (fixture.start) {
            const ms=performance.now()-fixture.start
            if (previous!==null && (longest===null || ms-previous>longest.duration_ms)) {
                longest={duration_ms:ms-previous,start_ms:previous,end_ms:ms}
            }
            previous=ms
        }
        const starting=this.state==='starting'
        const result=frame.call(this,seq)
        if (starting && this.state==='recording') {
            recording={started_ms:this.started, first_pose_ms:this.frames[0]?.[0]??null}
        }
        return result
    }
    fixture.pulses=pulses
    const ctx=document.querySelector('#stage').getContext('2d')
    const draw=ctx.drawImage
    let on=false
    fixture.deskTiming=()=>({
        time_origin_ms:performance.timeOrigin, measurement_start_ms:fixture.start,
        sampled_until_ms:performance.now()-fixture.start, max_gap:longest, recording
    })
    ctx.drawImage=function(...args) {
        draw.apply(this,args)
        if (!fixture.start) return
        const ms=performance.now()-fixture.start
        const pulse=pulses.some(t=>t<=ms && ms<t+440)
        if (on!==pulse) {
            fixture.gate.gain.value=pulse ? .3 : 0
            if (pulse) fixture.events.push(ms)
            on=pulse
        }
        ctx.fillStyle=on?'white':'black'
        ctx.fillRect(0,0,48,48)
    }
}
"""

LOST_RENDER = """
()=>{
    const original=window.fetch.bind(window)
    window.fetch=async (path,options)=>{
        const response=await original(path,options)
        if (path==='/render' && response.status===200 && !fixture.lostRender) {
            window.fetch=original
            fixture.lostRender=JSON.parse(options.body).seq
            // Interrupt a single reply after the host has published the picture.
            await response.arrayBuffer()
            throw TypeError('Failed to fetch')
        }
        return response
    }
}
"""

LOST_REPLY = """
channel=>{
    const original=window.fetch.bind(window)
    let sent=0,lost=null
    window.fetch=async (path,options)=>{
        if (path!=='/'+channel+'/chunk') return original(path,options)
        const response=await original(path,options)
        if (++sent===3 && response.ok) {
            // Withhold a real reply after the host has accepted the media.
            lost={body:options.body,result:await response.json()}
            const {signal}=options
            if (!signal.aborted) await new Promise(resolve=>signal.addEventListener('abort',resolve,{once:true}))
            throw signal.reason
        }
        if (sent===4 && lost && response.ok) {
            const result=await response.clone().json()
            fixture[channel+'Recovered']=options.body===lost.body &&
                JSON.stringify(result)===JSON.stringify(lost.result)
            lost=null
        }
        return response
    }
}
"""


def flash_times(path):
    command = ["ffmpeg","-nostdin","-hide_banner","-nostats","-xerror","-copyts","-i",path,
               "-an","-vf","crop=16:16:8:8,format=gray,settb=1/1000,showinfo","-f","null","-"]
    times, total, last, on = [], 0, 0, False
    with subprocess.Popen(command, stderr=subprocess.PIPE, text=True) as proc:
        for line in proc.stderr:
            match = re.search(r"\bpts:\s*(-?\d+).*mean:\[(\d+)",line)
            if match:
                last = int(match[1])/1000
                light = int(match[2])>175
                if light and not on:
                    times.append(last)
                total += 1
                on = light
        assert proc.wait()==0, "Video decode failed"
    return times, total, last


def tone_times(path):
    # FFmpeg can adjust timestamps before its audio filters. Match the original
    # decoded frame PTS from ffprobe to the same 48 kHz samples in the PCM stream.
    probe = ["ffprobe","-v","error","-select_streams","a:0","-show_entries",
             "frame=pts_time,nb_samples","-of","csv=p=0",path]
    command = ["ffmpeg","-nostdin","-v","error","-xerror","-copyts","-i",path,
               "-map","0:a:0","-ac","1","-ar",str(SAMPLE_RATE),"-f","s16le","-"]
    min_silence = SAMPLE_RATE//10
    times, end, silence = [], 0, min_silence
    with (
        subprocess.Popen(probe, stdout=subprocess.PIPE, text=True) as frames,
        subprocess.Popen(command, stdout=subprocess.PIPE) as proc,
    ):
        for line in frames.stdout:
            start, count = line.split(",")
            pts = round(float(start)*SAMPLE_RATE)
            data = array.array("h")
            data.fromfile(proc.stdout, int(count))
            if sys.byteorder!="little":
                data.byteswap()
            end = pts + len(data)
            # Only decoded silence separates tones. A timestamp gap alone is not a new onset.
            if max(data)<=1300 and min(data)>=-1300:
                silence += len(data)
                continue
            for i, sample in enumerate(data):
                if abs(sample)>1300:
                    if silence>=min_silence:
                        times.append((pts+i)/SAMPLE_RATE)
                    silence = 0
                else:
                    silence += 1
        assert frames.wait()==0, "Audio probe failed"
        assert not proc.stdout.read(1), "Audio frame lengths do not match decoded PCM"
        assert proc.wait()==0, "Audio decode failed"
    return times,end/SAMPLE_RATE


def sample_delta(audio_seconds, video_seconds):
    return round((audio_seconds-video_seconds)*SAMPLE_RATE)


def analyze(path):
    output = subprocess.check_output(["ffprobe","-v","error","-show_entries",
        "stream=codec_type,codec_name,width,height,sample_rate,start_time","-of","json",path])
    streams = json.loads(output)["streams"]
    assert {s["codec_type"] for s in streams}=={"audio","video"}
    video, count, end = flash_times(path)
    audio, audio_end = tone_times(path)
    diffs = [round(1000*sample_delta(a,v)/SAMPLE_RATE,3) for a,v in zip(audio,video)]
    return dict(streams=streams, frames=count, video_seconds=end, audio_seconds=audio_end,
                flashes=video, tones=audio, audio_minus_video_ms=diffs, bytes=path.stat().st_size)


def schedule(seconds, count):
    span = seconds*1000-2400
    if count<3 or span<(count-1)*1000:
        raise ValueError("Use at least three markers with one second between onsets")
    if count==3:
        return [1000,seconds*500,seconds*1000-1400]
    return [1000+round(i*span/(count-1)) for i in range(count)]


def receiver_position(path):
    # FFmpeg appends reports throughout the run. Ignore a partial final line.
    try:
        with path.open("rb") as stream:
            end = stream.seek(0, os.SEEK_END)
            stream.seek(max(0, end-4096))
            stamps = re.findall(rb"(?m)^out_time_us=(\d+)\r?\n", stream.read(4096))
    except FileNotFoundError:
        return None
    return int(stamps[-1])//1000 if stamps else None


def wait_for_receiver(page, path, target_ms):
    # Stop deliberately discards queued media. Delay the test click, never the operator's Stop.
    start = time.monotonic()
    first = position = receiver_position(path)
    while position is None or position < target_ms:
        if time.monotonic()-start >= 12:
            raise AssertionError(f"Receiver failed to reach {target_ms} ms before Stop, last position {position} ms")
        page.wait_for_timeout(100)
        position = receiver_position(path)
    return dict(target_ms=target_ms, first_ms=first, position_ms=position,
                waited_ms=round((time.monotonic()-start)*1000))


class ViewerTimeline:
    """Track adjacent draws on the viewer clock while keeping the timed windows separate."""

    def __init__(self):
        self.origin = None
        self.time_origin = None
        self.previous = None
        self.maximum = None

    def window(self, viewer, ms):
        time_origin, start, duration, between, draws = viewer.evaluate("""async ms=>{
            const between=draws.splice(0).map(d=>d.t)
            const start=performance.now()
            await new Promise(resolve=>setTimeout(resolve,ms))
            const duration=performance.now()-start
            return [performance.timeOrigin,start,duration,between,draws.splice(0).map(d=>d.t)]
        }""", ms)
        if self.origin is None:
            self.origin = start
            self.time_origin = time_origin
        else:
            self.observe(between)
        self.observe(draws)
        return duration, draws

    def observe(self, draws):
        for current in draws:
            if self.previous is not None:
                gap = current - self.previous
                if self.maximum is None or gap > self.maximum["duration_ms"]:
                    self.maximum = dict(duration_ms=gap, start_ms=self.previous-self.origin,
                                        end_ms=current-self.origin)
            self.previous = current

    def longest_gap(self):
        return self.maximum


def capture_timing(viewer, desk):
    origin_difference = viewer.time_origin - desk["time_origin_ms"]
    return dict(desk=desk, viewer_time_origin_ms=viewer.time_origin, viewer_window_start_ms=viewer.origin,
                viewer_time_origin_minus_desk_ms=origin_difference,
                viewer_start_since_desk_measurement_ms=origin_difference + viewer.origin - desk["measurement_start_ms"])


def measurement_windows(seconds, body):
    minutes, tail = divmod(seconds, 60)
    windows = [60] * minutes
    # Keep the final body check long enough to see the virtual camera cycle.
    if body and windows and 0 < tail < 6:
        windows[-1] -= 6 - tail
        tail = 6
    if tail:
        windows.append(tail)
    return windows


def capture(args, browser, url, destination=None, progress=None):
    import benchmark
    import verify

    pulses = schedule(args.seconds,args.markers)
    recording = not destination or args.both
    body = bool(args.inputs and getattr(args,"body",False))
    with browser.new_context(viewport={"width":1440,"height":1080}) as context:
        errors = []
        context.on("weberror", lambda err: errors.append(str(err.error)))
        desk = context.new_page()
        desk.add_init_script(SOURCE)
        desk.goto(url)
        verify.until(desk, "document.querySelector('#stage').dataset.sequence>0")
        desk.select_option("#size", str(args.size))
        desk.select_option("#fps", str(args.fps))
        desk.select_option("#background", "dark")
        if args.selected_mic:
            desk.evaluate("""()=>{navigator.mediaDevices.enumerateDevices=async()=>[
                {kind:'audioinput',deviceId:'tone',label:'Marker tone'}]}""")
            desk.click("#devices")
            desk.select_option("#microphoneId", "tone")
        desk.check("#mic")
        if args.inputs:
            desk.evaluate(TRACKING, args.drop_face_reply)
            desk.check("#webcam")
            if body:
                desk.check("#body")
                desk.evaluate(BODY_TRACKING)
        desk.click("#start")
        verify.until(desk, "fixture.gate && document.getElementById('mixState').textContent.includes('live')")
        if args.inputs:
            verify.until(desk, "document.getElementById('status').textContent.includes('Face live')", 40)
        desk.evaluate(MARKERS, pulses)
        if args.drop_record_reply:
            desk.evaluate(LOST_REPLY, "record")
        if args.drop_live_reply:
            desk.evaluate(LOST_REPLY, "live")
        with desk.expect_popup() as out:
            desk.click("#output")
        viewer = out.value
        viewer.wait_for_selector("#stage")
        viewer.evaluate(benchmark.VIEWER, 1)
        desk.bring_to_front()
        if destination:
            desk.evaluate("""()=>{
                const status=document.getElementById('liveStatus')
                fixture.retries=0
                new MutationObserver(()=>{
                    if (status.dataset.state==='retrying') fixture.retries++
                }).observe(status,{attributes:true,attributeFilter:['data-state']})
                const rate=document.getElementById('rate')
                let entered=null,elapsed=0,episodes=0,minimum=null
                new MutationObserver(()=>{
                    const limit=Number(rate.dataset.limited)
                    if (limit) {
                        minimum=Math.min(minimum??limit,limit)
                        if (entered===null) {
                            entered=performance.now()
                            episodes++
                        }
                    } else if (entered!==null) {
                        elapsed+=performance.now()-entered
                        entered=null
                    }
                }).observe(rate,{attributes:true,attributeFilter:['data-limited']})
                fixture.catchUp=()=>({episodes,minimum_fps:minimum,
                    ms:Math.round(elapsed+(entered===null?0:performance.now()-entered))})
            }""")
            desk.evaluate("document.getElementById('livePanel').open=true")
            if args.rate_control:
                desk.select_option("#rateControl", args.rate_control)
            rate_control = desk.input_value("#rateControl")
            assert rate_control == (args.rate_control or "capped")
            video_kbps = int(desk.input_value("#bitrate"))
            desk.fill("#server", destination)
            desk.fill("#streamKey", "sync-test")
            desk.evaluate("fixture.beforeStream=performance.now()")
            desk.click("#broadcast")
            verify.until(desk, "document.getElementById('liveStatus').dataset.state==='live'")
            assert desk.is_disabled("#rateControl") and desk.is_disabled("#bitrate")
        if recording:
            desk.click("#capture")
            verify.until(desk, "!document.getElementById('capture').disabled")
            assert desk.inner_text("#capture")=="Stop recording", desk.inner_text("#recordStatus")
        desk.evaluate("fixture.start=performance.now()")
        if args.drop_render_reply:
            desk.evaluate(LOST_RENDER)
        runs = []
        viewer_timeline = ViewerTimeline()
        for window in measurement_windows(args.seconds, body):
            before = benchmark.resources()
            duration, draws = viewer_timeline.window(viewer, window*1000)
            after = benchmark.resources()
            assert not desk.evaluate("document.getElementById('notice').textContent.includes('Studio disconnected')"), \
                "Studio disconnected during capture"
            assert len(draws)>=2, "Viewer stalled"
            if destination:
                assert desk.get_attribute("#liveStatus","data-state")=="live", desk.inner_text("#liveStatus")
            if recording:
                assert desk.inner_text("#capture")=="Stop recording", desk.inner_text("#recordStatus")
            intervals = [b-a for a,b in zip(draws,draws[1:])]
            row = dict(seconds=round(duration/1000,2), frames=len(draws), fps=round(len(draws)*1000/duration,2),
                       p95_ms=benchmark.p95(intervals), max_ms=round(max(intervals),2),
                       detector=desk.inner_text("#cadence"))
            if args.inputs:
                row["tracking"] = desk.evaluate("fixture.tracking()")
                if body:
                    row["body_tracking"] = desk.evaluate("fixture.bodyTracking()")
            if destination:
                row["render_limit"] = desk.evaluate("fixture.catchUp()")
            if before and after:
                ticks = sum(t-before[1].get(pid, 0) for pid,t in after[1].items())
                row["cpu_percent"] = round(100*ticks/os.sysconf("SC_CLK_TCK")/(after[0]-before[0]),1)
                row["rss_mib"] = after[2]
                row["load1"] = round(after[3],2)
            print(row,flush=True)
            runs.append(row)
        timing = capture_timing(viewer_timeline, desk.evaluate("fixture.deskTiming()"))
        if args.drop_render_reply:
            assert desk.evaluate("""fixture.lostRender>0 &&
                Number(document.getElementById('stage').dataset.sequence)>fixture.lostRender"""), \
                "The desk did not display a newer picture after the lost render reply"
        if recording:
            desk.click("#capture")
            verify.until(desk, "!document.getElementById('capture').disabled", 30)
            assert desk.is_enabled("#download"), desk.inner_text("#recordStatus")
            if args.drop_record_reply:
                assert desk.evaluate("fixture.recordRecovered"), "Lost recording reply did not recover exactly once"
        if args.both:
            # A missed pulse during the take cannot be replaced by the live-only marker.
            recorded = desk.evaluate("fixture.events.length")
            desk.evaluate("fixture.pulses.push(performance.now()-fixture.start+300)")
            verify.until(desk, f"fixture.events.length>{recorded} && performance.now()-fixture.start>fixture.events.at(-1)+1500")
        if destination:
            if progress is not None:
                # Count from before the broadcast click so the target includes startup and all 440 ms of the flash.
                target = desk.evaluate("Math.ceil(fixture.start-fixture.beforeStream+fixture.events.at(-1)+600)")
                assert target and target > 0, "No marker was displayed"
                receipt = wait_for_receiver(desk, progress, target)
                print("Receiver before Stop", receipt, flush=True)
            assert desk.get_attribute("#liveStatus","data-state")=="live", desk.inner_text("#liveStatus")
            if args.drop_live_reply:
                assert desk.evaluate("fixture.liveRecovered"), "Lost live reply did not recover exactly once"
            catch_up = desk.evaluate("fixture.catchUp()")
            desk.click("#broadcast")
            verify.until(desk, "document.getElementById('liveStatus').dataset.state==='idle'")
            assert desk.is_enabled("#rateControl") and desk.is_enabled("#bitrate")
            retries = desk.evaluate("fixture.retries")
            assert retries == 0, "Broadcast reconnected during capture"
        events = desk.evaluate("fixture.events")
        desk.click("#stop")
        assert not errors, errors
        viewer.close()
        verify.quit_studio(desk)
        result = dict(pulses_ms=events, runs=runs, target_fps=args.fps, render_size=args.size, workers=args.workers,
                      viewer_max_gap=viewer_timeline.longest_gap(), timing=timing)
        if destination:
            result["rate_control"] = rate_control
            result["video_kbps"] = video_kbps
            result["broadcast_retries"] = retries
            if progress is not None:
                result["receiver_stop"] = receipt
            result["render_limit"] = catch_up
            print("Broadcast render limit", catch_up, flush=True)
        if args.drop_record_reply:
            result["record_reply_recovered"] = True
        if args.drop_live_reply:
            result["live_reply_recovered"] = True
        if args.drop_render_reply:
            result["render_reply_recovered"] = True
        if args.both:
            result["recorded_markers"] = recorded
        return result


class MediaArgumentParser(argparse.ArgumentParser):
    def _get_option_tuples(self, option_string):
        # Exact options are handled before argparse searches for abbreviations.
        # Keep --body out of that search so existing prefixes keep their meaning.
        return [match for match in super()._get_option_tuples(option_string) if match[1] != "--body"]


def parse_args(argv=None):
    import verify

    parser = MediaArgumentParser(description=__doc__)
    parser.add_argument("model",type=Path)
    parser.add_argument("--bin",type=verify.binary_directory,default=verify.ROOT/"out/rust/release")
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--embedded",action="store_true")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--broadcast",action="store_true",help="Measure a local RTMP receiver")
    mode.add_argument("--both",action="store_true",help="Record locally during a loopback RTMP broadcast")
    parser.add_argument("--rate-control", choices=("capped","average"), help="Override the desk's video rate control")
    parser.add_argument("--fps",type=int,choices=(15,30,60),default=30)
    parser.add_argument("--seconds",type=int,default=12)
    parser.add_argument("--markers",type=int,default=3,
                        help="Flash and tone count during the run. --both adds one after recording stops.")
    parser.add_argument("--height",type=int,choices=(540,1080),default=1080)
    parser.add_argument("--size",type=int,default=384)
    parser.add_argument("--workers",type=int,choices=range(1,5),default=4)
    parser.add_argument("--inputs",type=Path)
    parser.add_argument("--assets",type=Path)
    parser.add_argument("--selected-mic",action="store_true",help="Route the marker tone through a named microphone")
    parser.add_argument("--drop-record-reply",action="store_true",
                        help="Withhold a committed upload response until timeout and verify the retry")
    parser.add_argument("--drop-live-reply",action="store_true",
                        help="Withhold a live upload response until timeout and verify the retry")
    parser.add_argument("--drop-render-reply",action="store_true",
                        help="Interrupt one render response and require a newer picture on the desk")
    parser.add_argument("--body",action="store_true",
                        help="With --inputs, require fresh shoulder and hand signals used by the desk")
    parser.add_argument("--drop-face-reply",action="store_true",
                        help="Withhold one detector result and require a fresh pose during virtual camera input")
    args = parser.parse_args(argv)
    if args.body and not args.inputs:
        parser.error("--body requires --inputs")
    if args.drop_face_reply and (not args.inputs or args.seconds<12):
        parser.error("--drop-face-reply requires --inputs and at least 12 seconds")
    if args.drop_live_reply and not (args.broadcast or args.both):
        parser.error("--drop-live-reply requires --broadcast or --both")
    if args.rate_control and not (args.broadcast or args.both):
        parser.error("--rate-control requires --broadcast or --both")
    if args.drop_record_reply and args.broadcast:
        parser.error("--drop-record-reply requires recording. Use --both to include the broadcast.")
    if not __debug__ or args.seconds<6 or (args.inputs and not args.assets):
        parser.error("Enable assertions, use at least 6 seconds and provide --assets with --inputs")
    try:
        schedule(args.seconds,args.markers)
    except ValueError as error:
        parser.error(str(error))
    return args


@contextmanager
def inspection_browser(args, verify, flags, folder, *, executable=None):
    if sys.platform == "linux" and args.embedded and args.both:
        from verify_media_pipe import launch
        with launch(flags, folder, executable=executable) as browser:
            yield browser
    else:
        if executable is not None:
            raise ValueError("Inspection executable requires Linux --embedded --both")
        with verify.sync_playwright() as pw, pw.chromium.launch(args=flags) as browser:
            yield browser


def main(*, inspection_executable=None):
    import verify

    args = parse_args()
    if sys.platform == "linux" and args.embedded and args.both:
        from verify_media_process import interruptions, owned_process

        with interruptions() as protect:
            run(args, verify, inspection_executable, protect, owned_process)
    else:
        run(args, verify, inspection_executable, lambda manager: manager)


def run(args, verify, inspection_executable, protect, studio_process=None):
    args.output.mkdir(parents=True,exist_ok=False)
    cmd = ([args.bin/"soul2d-editor","--studio"] if args.embedded else
           [sys.executable,"-I",HERE/"host.py","--core",args.bin/"soul2d-core"])
    if args.assets:
        cmd += ["--assets",args.assets]
    cmd += ["--height",str(args.height),"--workers",str(args.workers),"--recordings",args.output,
            "--no-browser",args.model]
    original = verify.digest(args.model)
    start_studio = studio_process or subprocess.Popen
    with protect(tempfile.TemporaryDirectory()) as temp:
        flags = verify.media(Path(temp),args.inputs.resolve() if args.inputs else None)
        with protect(inspection_browser(args, verify, flags, temp, executable=inspection_executable)) as browser, \
                protect(start_studio(cmd,stdout=subprocess.PIPE,text=True)) as app:
            try:
                url = app.stdout.readline().strip()
                assert url.startswith("http://127.0.0.1:")
                if args.broadcast or args.both:
                    destination = verify.stream_destination()
                    program = args.output/"received.flv"
                    progress = Path(temp)/"receiver-progress.txt"
                    with protect(verify.receiver(destination,program,progress)) as receiver:
                        report = capture(args,browser,url,destination,progress)
                        assert receiver.wait(timeout=10)==0
                else:
                    report = capture(args,browser,url)
                    program, = args.output.glob("*/program.webm")
                assert app.wait(timeout=20)==0
            finally:
                if studio_process is None and app.poll() is None:
                    app.terminate()
    assert verify.digest(args.model)==original
    outputs = {"sync.json": program}
    if args.both:
        recording, = args.output.glob("*/program.webm")
        outputs = {"sync.json": recording, "receiver-sync.json": program}
    results = []
    for name, path in outputs.items():
        result = dict(report, file=path.name, **analyze(path))
        if args.both and path==recording:
            result["pulses_ms"] = result["pulses_ms"][:result["recorded_markers"]]
        (args.output/name).write_text(json.dumps(result,indent=2)+"\n",encoding="utf-8")
        print(path.name, result["streams"], result["audio_minus_video_ms"],flush=True)
        results.append(result)
    for result in results:
        extra = int(args.both and result["file"]==program.name)
        check(result, args.height, args.markers+extra)
    print("PASS all markers within 80 ms",flush=True)
    if args.inputs:
        check_tracking(results[0]["runs"],args.drop_face_reply)
        print("PASS continuous virtual face tracking",flush=True)
    if args.body:
        check_body_tracking(results[0]["runs"])
        print("PASS fresh shoulder and hand signals used by desk motion",flush=True)


def check_body_tracking(runs):
    assert runs, "No body tracking measurement windows"
    previous = {"shoulder": -1, "hand": -1}
    for window, row in enumerate(runs, 1):
        for group in previous:
            sample = row["body_tracking"][group]
            assert sample and sample["used_ms"] >= sample["sample_ms"] >= 0 \
                and sample["sample_ms"] > previous[group] and sample["values"] and sample["motion"], \
                f"No fresh {group} used by desk motion in window {window}"
            previous[group] = sample["sample_ms"]


def check_tracking(runs, drop):
    # The fixture cycles through 90 pictures, 30 with a face. Allow three complete cycles plus scheduling slack. Count
    # pictures, not time: a busy computer slows the virtual camera from 25 pictures a second to fewer than 10.
    last = runs[-1]["tracking"]
    assert last["used"]>0, ("No fresh face pose after recording started", last)
    for row in runs:
        stats = row["tracking"]
        assert stats["max_gap_pictures"]<=300 and stats["max_gap_ms"]<=60000, ("Virtual face tracking stalled", stats)
    if drop:
        assert last["withheld"] and last["recovered_ms"] is not None, ("Face reply recovery missing", last)


def check(report, height, expected):
    video, = [s for s in report["streams"] if s["codec_type"]=="video"]
    assert video["height"]==height and video["width"]==height*16//9
    counts = {name:len(report[name]) for name in ("pulses_ms","tones","flashes")}
    assert all(count==expected for count in counts.values()), (expected,counts)
    assert max(map(abs,report["audio_minus_video_ms"]))<=80
    assert abs(sample_delta(report["audio_seconds"], report["video_seconds"]))<.25*SAMPLE_RATE


if __name__=="__main__":
    main()
