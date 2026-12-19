import {absolute,channels,clamp,mapPose} from './motion.js'

// Wire version 1 orders normalized channels by name, independently of either model's parameter IDs.
const names=Object.keys(channels).sort()
export const channelCount=names.length

export function packMotion(slot,values) {
    const packet=new Int16Array(channelCount)
    for (const [i,key] of names.entries()) {
        const missing=key==='eyeL' || key==='eyeR'?1:0
        packet[i]=missing*32767
        const binding=slot.map[key]
        if (!binding) continue
        const [id,axis]=binding.split(':').map(Number)
        const param=slot.model.params.find(p=>p.uuid===id)
        const value=values[id]?.[axis]
        if (!param || !Number.isFinite(value)) continue
        const lo=param.min[axis],hi=param.max[axis]
        const mid=absolute.has(key)?lo:param.defaults[axis]
        const range=value<mid?mid-lo:hi-mid
        if (range>0) packet[i]=Math.round(32767*clamp((value-mid)/range))
    }
    return packet
}

export function unpackMotion(slot,packet) {
    const sample={}
    for (const [i,key] of names.entries()) sample[key]=packet[i]/32767
    return mapPose(sample,slot.map,slot.model.params,false)
}
