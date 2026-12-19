export function rms(samples) {
    let energy=0
    for (let i=0;i<samples.length;i++) energy+=samples[i]*samples[i]
    return Math.sqrt(energy/samples.length)
}

export class Mixer {
    constructor() {
        this.volume=1
        this.inputs=0
    }
    set(volume,muted) {
        this.volume=muted||!Number.isFinite(volume)?0:Math.min(2,Math.max(0,volume))
        if (this.gain) this.gain.gain.value=this.volume
    }
    acquire() {
        if (this.closed) throw Error('Audio mixer closed')
        this.context??=new AudioContext({sampleRate:48000})
        this.inputs++
        return this.context
    }
    attach(analyser) {
        if (this.closed) throw Error('Audio mixer closed')
        if (!this.output) {
            const ctx=this.context
            const gain=ctx.createGain()
            gain.gain.value=this.volume
            const meter=ctx.createAnalyser()
            meter.fftSize=1024
            gain.connect(meter)
            const silentClock=ctx.createConstantSource()
            silentClock.offset.value=0
            silentClock.connect(gain)
            const destination=ctx.createMediaStreamDestination()
            meter.connect(destination)
            silentClock.start()
            this.silentClock=silentClock
            this.gain=gain
            this.meter=meter
            this.samples=new Float32Array(meter.fftSize)
            this.output=destination.stream.getAudioTracks()[0]
        }
        analyser.connect(this.gain)
    }
    release() {
        this.inputs--
        if (!this.inputs && !this.output && this.context) {
            this.context.close()
            this.context=null
        }
    }
    level() {
        if (!this.inputs || !this.volume || !this.meter || this.context.state!=='running') return 0
        this.meter.getFloatTimeDomainData(this.samples)
        return Math.min(1,rms(this.samples))
    }
    track() {
        return this.output?.readyState==='live'?this.output:null
    }
    close() {
        this.closed=true
        this.silentClock?.stop()
        this.output?.stop()
        this.context?.close()
        this.silentClock=this.output=this.context=this.gain=this.meter=this.samples=null
    }
}
