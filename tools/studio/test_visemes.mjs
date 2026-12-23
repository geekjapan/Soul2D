import assert from 'node:assert/strict'
import test from 'node:test'
import {Visemes, VOWELS, articulate, validProfile} from './visemes.js'

// A harmonic source through three resonances. Keep these two voices independent
// of the classifier so a change to its reference spectra can break the tests.
const voices=[
    {A:[745,1210,2640],I:[277,2280,3120],U:[315,1340,2550],E:[500,1900,2620],O:[485,840,2670]},
    {A:[845,1370,2840],I:[325,2670,3290],U:[390,1510,2720],E:[600,2180,2970],O:[555,970,2800]},
]
function frame(signal,rms=.1,sampleRate=48000,n=1024) {
    const samples=Float32Array.from({length:n},(_,i)=>signal(i/sampleRate))
    const scale=rms/(Math.sqrt(samples.reduce((s,x)=>s+x*x,0)/n)||1)
    return {sampleRate,samples:samples.map(x=>x*scale)}
}

function vowel([f1,f2,f3],pitch=146,rms=.1,rate=48000,n=1024) {
    const harmonics=[]
    for (let k=1;k*pitch<4500;k++) {
        const f=k*pitch
        const resonance=(hz,width)=>hz**2/Math.hypot(hz**2-f**2,width*f)
        const amplitude=resonance(f1,94)*resonance(f2,118)*resonance(f3,158)/k**.88
        harmonics.push(t=>amplitude*Math.sin(2*Math.PI*f*t+1.6*k))
    }
    return frame(t=>harmonics.reduce((sum,h)=>sum+h(t),0),rms,rate,n)
}

function noise(rms,persistence=0) {
    let seed=19,previous=0
    return frame(()=>{
        seed=Math.imul(1664525,seed)+1013904223|0
        previous=persistence*previous+seed/2**31
        return previous
    },rms)
}

function checkVowel(result,label) {
    assert.equal(result.state,'voiced')
    assert.equal(result.vowel,label)
    assert.ok(result.weights[label]>.35)
    assert.equal(result.weights[label],Math.max(...Object.values(result.weights)))
    assert.ok(Math.abs(Object.values(result.weights).reduce((s,x)=>s+x,0)-result.level)<1e-6)
    for (const value of [result.level,result.mouth,result.roundness,...Object.values(result.weights)])
        assert.ok(value>=0 && value<=1)
    assert.ok(Math.abs(result.width)<=1 && Math.abs(result.smile)<=1)
}

test('two voices change vowels in mid-phrase across speech and singing pitches',()=>{
    const actor=new Visemes()
    for (const speaker of voices) for (const rate of [44100,48000]) for (const n of [1024,2048]) {
        for (const pitch of [112,168,220,294,330]) {
            const poses={}
            for (const letter of 'AIUEO') {
                const pose=actor.sample(vowel(speaker[letter],pitch,.1,rate,n))
                checkVowel(pose,letter)
                poses[letter]=pose
            }
            assert.ok(poses.A.mouth>poses.I.mouth && poses.A.mouth>poses.O.mouth)
            assert.ok(poses.I.width>0 && poses.E.width>0 && poses.O.width<0 && poses.U.width<0)
            assert.ok(poses.O.roundness>poses.E.roundness && poses.U.roundness>poses.A.roundness)
        }
    }
})

test('direct formant tones give distinct poses at the same loudness',()=>{
    const actor=new Visemes()
    for (const [label,[a,b]] of Object.entries(voices[0])) {
        const wave=frame(t=>Math.sin(2*Math.PI*a*t)+.45*Math.sin(2*Math.PI*b*t))
        checkVowel(actor.sample(wave),label)
    }
})

test('the lips of an estimate are those of its vowel shares, so cues and sound agree',()=>{
    const {weights,...pose}=new Visemes().sample(vowel(voices[0].O))
    const {mouth,width,roundness,smile}=articulate(weights)
    assert.deepEqual([mouth,width,roundness,smile],[pose.mouth,pose.width,pose.roundness,pose.smile])
    assert.deepEqual(articulate({A:0,I:.5,U:0,E:0,O:0}),
        {weights:{A:0,I:.5,U:0,E:0,O:0},mouth:.17,width:.5,roundness:0,smile:.36})
})

test('sung notes with vibrato retain the vowel through A4',()=>{
    const actor=new Visemes()
    const singer={A:[725,1210,2650],I:[300,2310,3010],U:[335,1260,2640],E:[510,1920,2600],O:[495,890,2450]}
    for (const pitch of [350,392,440]) for (const [letter,[a,b,c]] of Object.entries(singer)) {
        // A second synthesis model uses triangular bands and vibrato.
        const wave=frame(t=>{
            const phase=2*Math.PI*pitch*t+.1*Math.sin(2*Math.PI*t*5)
            let sum=0
            for (let k=1;k*pitch<4600;k++) {
                const band=(center,width)=>Math.max(0,1-Math.abs(k*pitch-center)/width)
                const amplitude=(.03+band(a,235)+.76*band(b,305)+.24*band(c,360))/Math.sqrt(k)
                sum+=amplitude*Math.cos(k*phase+k*k*.67)
            }
            return sum
        },.08,48000,2048)
        checkVowel(actor.sample(wave),letter)
    }
})

test('a lost or malformed source releases control, silence closes instantly, tones and noise have no vowel',()=>{
    const actor=new Visemes()
    const voice=vowel(voices[0].A)
    checkVowel(actor.sample(voice),'A')
    const invalid=voice.samples.slice()
    invalid[12]=NaN
    for (const wave of [undefined,null,{}, {...voice,sampleRate:0},{...voice,samples:invalid}])
        assert.equal(actor.sample(wave),undefined)
    for (const wave of [frame(()=>0),frame(()=>1),noise(.005)]) {
        const result=actor.sample(wave)
        assert.equal(result.state,'silence')
        assert.equal(result.mouth,0)
        assert.equal(result.level,0)
        assert.equal(result.vowel,null)
        assert.deepEqual(result.weights,{A:0,I:0,U:0,E:0,O:0})
    }
    const tones=[65,120,440,880,1240,3200,6000].map(f=>frame(t=>Math.sin(2*Math.PI*f*t)))
    for (const wave of [noise(.18),noise(.08,.98),...tones]) {
        const result=actor.sample(wave)
        assert.equal(result.state,'unvoiced')
        assert.equal(result.vowel,null)
        assert.ok(result.mouth<.15)
        assert.equal(actor.calibrate('A',wave),false)
    }
    checkVowel(actor.sample(voice),'A')
})

test('room and voice calibration control quiet and partial speech without changing another actor',()=>{
    const actor=new Visemes(),other=new Visemes()
    const room=noise(.012),speech=vowel(voices[0].A,155,.046)
    assert.ok(actor.calibrate('silence',room))
    assert.equal(actor.sample(room).state,'silence')
    assert.equal(other.sample(room).state,'unvoiced')
    assert.ok(actor.calibrate('voice',speech))
    assert.equal(actor.sample(speech).level,1)
    assert.ok(actor.calibrate('silence',room))
    assert.equal(actor.sample(speech).level,1)
    assert.ok(other.sample(speech).level<.6)
    const partial=actor.sample(vowel(voices[0].A,155,.035))
    assert.ok(partial.mouth>.25 && partial.mouth<.6)
    assert.ok(actor.sample(speech,6).mouth<actor.sample(speech,12).mouth)
    const before=actor.profile()
    for (const [kind,wave] of [['I',undefined],['voice',room],['silence',noise(.25)],['silence',speech],['Q',speech]])
        assert.equal(actor.calibrate(kind,wave),false)
    assert.deepEqual(actor.profile(),before)
})

test('speaker calibration survives JSON without retaining the microphone buffer or sharing profiles',()=>{
    const actor=new Visemes()
    const take=vowel(voices[0].E,171)
    assert.equal(actor.sample(take).vowel,'E')
    assert.ok(actor.calibrate('I',take))
    take.samples.fill(0)
    const profile=JSON.parse(JSON.stringify(actor.profile()))
    assert.ok(validProfile(profile))
    const restored=new Visemes(profile)
    profile.vowels.I.fill(0)
    actor.profile().vowels.I.fill(0)
    const next=vowel(voices[0].E,174,.12,44100,2048)
    for (const speaker of [actor,restored]) checkVowel(speaker.sample(next),'I')
    assert.equal(new Visemes().sample(next).vowel,'E')
    for (const label of VOWELS) assert.ok(actor.calibrate(label,vowel(voices[1][label])))
    assert.equal(Object.keys(actor.profile().vowels).length,5)
    assert.ok(JSON.stringify(actor.profile()).length<2500)
})

test('rejects malformed profiles, unknown fields, unbounded values and invalid spectra',()=>{
    const good=new Visemes().profile()
    assert.ok(validProfile(good))
    const extra=Object.assign([1,...Array(18).fill(0)],{samples:[1]})
    const bad=[null,{},[],{...good,version:2},{...good,raw:[]},{...good,gate:NaN},{...good,gate:-1},
        {...good,gate:good.voice},{...good,voice:'0.8'},{...good,voice:Infinity}]
    for (const vowels of [[],null,{X:[]},{I:[]},{A:Array(19)},{O:Array(19).fill(0)},
        {A:extra},{A:Array(19).fill(.5)},{U:[-1,...Array(18).fill(0)]},{E:[Infinity,...Array(18).fill(0)]}])
        bad.push({...good,vowels})
    for (const profile of bad) {
        assert.equal(validProfile(profile),false)
        assert.throws(()=>new Visemes(profile),TypeError)
    }
})

// Set VISEME_BENCH=1 to repeat the hot path on 48 kHz, 2048-sample frames.
// Keep synthesis, setup and warm-up out of the timed section.
if (process.env.VISEME_BENCH) test('benchmark 1000 microphone estimates',t=>{
    const actor=new Visemes()
    const frames=[112,168,220,294,330].flatMap(pitch=>VOWELS.map(label=>({
        label,wave:vowel(voices[1][label],pitch,.1,48000,2048),
    })))
    for (let i=0;i<200;i++) actor.sample(frames[i%frames.length].wave)
    const times=[]
    for (let run=0;run<5;run++) {
        let correct=0
        const start=performance.now()
        for (let i=0;i<1000;i++) {
            const {label,wave}=frames[i%frames.length]
            const result=actor.sample(wave)
            if (result.vowel===label && result.mouth>0) correct++
        }
        times.push(performance.now()-start)
        assert.equal(correct,1000)
    }
    t.diagnostic('Milliseconds per 1000 valid estimates, 5 runs: '+times.map(ms=>ms.toFixed(2)).join(', '))
})
