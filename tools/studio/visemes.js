// Approximate Japanese vowel resonances in Hz and the corresponding rig controls.
// These are broad starting points. A performer can teach any subset of vowels.
const shapes={
    A:{f1:790,f2:1250,mouth:1,   width:.14, roundness:.05},
    I:{f1:295,f2:2390,mouth:.34, width:1,   roundness:0},
    U:{f1:345,f2:1370,mouth:.31, width:-.6, roundness:.72},
    E:{f1:520,f2:1980,mouth:.63, width:.72, roundness:0},
    O:{f1:520,f2:900, mouth:.74, width:-.9, roundness:1},
}
export const VOWELS=Object.freeze(Object.keys(shapes))

// The lip controls of a blend of vowels, given the share of each.
export function articulate(weights) {
    const lips={weights,mouth:0,width:0,roundness:0,smile:0}
    for (const letter of VOWELS) {
        const weight=weights[letter],shape=shapes[letter]
        lips.mouth+=weight*shape.mouth
        lips.width+=weight*shape.width
        lips.roundness+=weight*shape.roundness
    }
    lips.smile=.72*lips.width
    return lips
}

// Measure the spectral envelope in overlapping bands. Frequency weighting
// counters vocal tilt. Compression keeps a weak second resonance visible.
const bins=129, bandCount=19
const filters=Array.from({length:bandCount},(_,i)=>Float64Array.from({length:bins},(_,j)=>{
    const distance=(25*j-200-i*150)/(i<6?128:175)
    return j<6?0:(j/16)**1.25*Math.exp(-.5*distance*distance)
}))
function envelope(power) {
    const bands=filters.map(filter=>{
        let energy=0
        for (let j=6;j<bins;j++) energy+=filter[j]*power[j]
        return energy**.3
    })
    const norm=Math.hypot(...bands)
    return bands.map(x=>x/norm)
}

// Cover both clear and steeply rolled-off voices at several vocal tract lengths.
for (const shape of Object.values(shapes)) {
    shape.references=[]
    for (const scale of [.91,1,1.12]) {
        const a=shape.f1*scale,b=shape.f2*scale,c=2750*scale
        const clear=[],soft=[]
        for (let j=0;j<bins;j++) {
            const hz=25*j
            const bell=(center,width)=>Math.exp(-.5*((hz-center)/width)**2)
            const pole=(center,width)=>center**2/Math.hypot(center**2-hz**2,hz*width)
            clear.push(((bell(a,87)+.7*bell(b,132)+.22*bell(c,175)+.025)/(j||1)**.65)**2)
            soft.push((pole(a,90)*pole(b,120)*pole(c,165)/(j||1)**.85)**2)
        }
        shape.references.push(envelope(clear),envelope(soft))
    }
}

function measure(wave) {
    const {samples,sampleRate}=wave??{}
    if (!(samples instanceof Float32Array) || ![1024,2048].includes(samples.length)
        || !Number.isFinite(sampleRate) || sampleRate<32000 || sampleRate>96000) return
    let sum=0,square=0
    for (let i=0;i<samples.length;i++) {
        sum+=samples[i]
        square+=samples[i]*samples[i]
    }
    const mean=sum/samples.length
    const rms=Math.sqrt(Math.max(0,square/samples.length-mean*mean))
    if (Number.isFinite(rms)) return {mean,rms}
}

// Look for a recurring waveform at voice pitches from 70 to 600 Hz. Emphasize
// changes between samples so low-frequency room noise cannot dominate the test.
function periodic(signal,rate) {
    const high=new Float64Array(signal.length)
    for (let i=1;i<signal.length;i++) high[i]=signal[i]-.9*signal[i-1]
    const limit=Math.min(signal.length*.57,rate/70)
    for (let lag=Math.ceil(rate/600);lag<=limit;lag++) {
        let cross=0,energy=0
        for (let i=lag+1;i<high.length;i++) {
            const x=high[i],y=high[i-lag]
            cross+=x*y
            energy+=x*x+y*y
        }
        if (2*cross>.4*energy) return true
    }
    return false
}

function spectrum({samples,sampleRate},{mean,rms}) {
    // Average four samples before decimation, then apply a Hann window.
    const n=samples.length/4
    const signal=new Float64Array(n)
    for (let i=0;i<n;i++) {
        const j=i*4
        signal[i]=(samples[j]+samples[j+1]+samples[j+2]+samples[j+3])/4-mean
    }
    if (!periodic(signal,sampleRate/4)) return
    for (let i=0;i<n;i++) signal[i]*=.5-.5*Math.cos(2*Math.PI*i/n)
    // Goertzel power every 25 Hz up to 3200 Hz. A voiced frame has a
    // concentrated peak plus energy away from that peak's window sidelobes.
    const power=new Float64Array(bins)
    let peak=1
    // Pair adjacent bins so their recurrences can run independently.
    const step=2*Math.PI*25*4/sampleRate
    for (let j=1;j<bins;j+=2) {
        const c0=2*Math.cos(step*j),c1=2*Math.cos(step*(j+1))
        let u0=0,v0=0,u1=0,v1=0
        for (let i=0;i<n;i++) {
            const next0=signal[i]+c0*u0-v0,next1=signal[i]+c1*u1-v1
            v0=u0
            u0=next0
            v1=u1
            u1=next1
        }
        power[j]=u0*u0+v0*v0-c0*u0*v0
        power[j+1]=u1*u1+v1*v1-c1*u1*v1
        if (power[j]>power[peak]) peak=j
        if (power[j+1]>power[peak]) peak=j+1
    }
    if (power[peak]<.01*(n*rms)**2) return
    for (let j=4;j<bins;j++)
        if (Math.abs(j-peak)>7 && power[j]>.001*power[peak]) return envelope(power)
}

function similarity(a,b) {
    let sum=0
    for (let i=0;i<bandCount;i++) sum+=a[i]*b[i]
    return sum
}

const record=x=>x!=null && Object.getPrototypeOf(x)===Object.prototype
export function validProfile(p) {
    if (!record(p) || Object.keys(p).length!==4 || p.version!==1 || !record(p.vowels)
        || !Number.isFinite(p.gate) || p.gate<.001 || p.gate>.2
        || !Number.isFinite(p.voice) || p.voice<p.gate+.003 || p.voice>1) return false
    for (const [letter,bands] of Object.entries(p.vowels)) {
        if (!VOWELS.includes(letter) || !Array.isArray(bands) || bands.length!==bandCount
            || Object.keys(bands).length!==bandCount) return false
        for (const x of bands) if (!Number.isFinite(x) || x<0 || x>1) return false
        if (Math.abs(similarity(bands,bands)-1)>1e-6) return false
    }
    return true
}

export class Visemes {
    #profile
    constructor(profile={version:1,gate:.009,voice:.009+1/12,vowels:{}}) {
        if (!validProfile(profile)) throw new TypeError('Invalid voice profile')
        this.#profile=structuredClone(profile)
    }
    profile() {
        return structuredClone(this.#profile)
    }
    calibrate(kind,wave) {
        const reading=measure(wave)
        if (!reading) return false
        const {rms}=reading,p=this.#profile
        if (kind==='silence') {
            const gate=Math.max(.001,2*rms)
            if (gate>.2 || (rms>.001 && spectrum(wave,reading))) return false
            p.gate=gate
            if (p.voice<gate+.003) p.voice=gate+1/12
        } else {
            if (rms<p.gate+.003 || rms>1) return false
            const bands=spectrum(wave,reading)
            if (!bands) return false
            if (kind==='voice') p.voice=rms
            else if (VOWELS.includes(kind)) p.vowels[kind]=bands
            else return false
        }
        return true
    }
    sample(wave,gain=12) {
        const reading=measure(wave)
        if (!reading) return
        const {rms}=reading,{gate,voice,vowels}=this.#profile
        const level=Math.min(1,Math.max(0,(rms-gate)/(voice-gate)*(Number.isFinite(gain)?gain:12)/12))
        const weights={A:0,I:0,U:0,E:0,O:0}
        const result={state:'silence',rms,level,vowel:null,...articulate(weights)}
        if (!level) return result
        const bands=spectrum(wave,reading)
        if (!bands) return {...result,state:'unvoiced',mouth:.08*level}
        let best=-Infinity,vowel
        for (const letter of VOWELS) {
            let score=0
            for (const ref of shapes[letter].references) score=Math.max(score,similarity(bands,ref))
            if (vowels[letter]) score=Math.max(score,similarity(bands,vowels[letter])+.025)
            weights[letter]=score
            if (score>best) {best=score;vowel=letter}
        }
        // Blend near matches continuously, scaling total articulation by loudness.
        let total=0
        for (const letter of VOWELS) {
            weights[letter]=Math.exp(50*(weights[letter]-best))
            total+=weights[letter]
        }
        for (const letter of VOWELS) weights[letter]=level*weights[letter]/total
        return {...result,state:'voiced',vowel,...articulate(weights)}
    }
}
