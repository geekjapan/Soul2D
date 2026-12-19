import {Peer} from './peer.js'
import {packMotion,unpackMotion} from './remote_motion.js'

const $=id=>document.getElementById(id)
const badge={
    idle:'Off',creating:'Preparing',inviting:'Inviting',replying:'Reply ready',
    connecting:'Connecting',interrupted:'Reconnecting',closed:'Off',failed:'Offline',
}
const quality={waiting:'Waiting',live:'Live',stale:'Signal lost',paused:'Paused'}

export function iceSettings(input,user,password,relay) {
    const url=input.trim()
    if (!url && !relay && !user && !password) return {iceServers:[]}
    const parts=/^(stun|turn|turns):([a-zA-Z0-9.-]+|\[[0-9a-fA-F:]+\])(?::([0-9]{1,5}))?(\?transport=(?:udp|tcp))?$/.exec(url)
    if (!parts || parts[3] && !(Number(parts[3])>=1 && Number(parts[3])<=65535))
        throw Error('Enter one STUN or TURN address, for example stun:host:3478.')
    const server={urls:url}
    if (parts[1]==='stun') {
        if (relay || user || password || parts[4]) throw Error('Relay, credentials and transport options require TURN.')
    } else {
        if (!user.trim() || !password) throw Error('Enter the TURN username and password.')
        Object.assign(server,{username:user,credential:password})
    }
    return {iceServers:[server],iceTransportPolicy:relay?'relay':'all'}
}

export function guestPanel(slots,setSource) {
    const second=slots[1]
    const available=typeof RTCPeerConnection==='function'
    let peer,operation=0,busy=false,stopped=false
    $('hostSetup').hidden=!second
    $('hostHelp').hidden=!!second

    function updateBadge() {
        let state=peer.state
        let label=badge[state]
        if (state==='connected') {
            if (peer.role==='guest') {
                state=peer.sharing?'sharing':'connected'
                label=peer.sharing?(peer.quality==='paused'?'Paused':'Sharing 1'):'Ready'
            } else label='2 · '+quality[peer.quality]
        }
        if ($('peerBadge').textContent!==label) {
            $('peerBadge').textContent=label
            $('peerBadge').dataset.state=state
        }
    }
    function changed() {
        if (!peer) return
        const {state,role,sharing,code}=peer
        const free=!role
        const host=role==='host'
        const ready=state==='connected'
        const receiving=host && (ready || state==='interrupted' && second?.source==='remote')
        if (receiving && second && second.source!=='remote') {
            second.device.stop()
            setSource(second,'remote')
        } else if (!receiving && second?.source==='remote') setSource(second,'idle')
        $('peerStatus').textContent=stopped?'Studio disconnected.':available?(peer.message||'No remote connection.'):
            'This browser cannot make a WebRTC connection.'
        $('peerSetup').hidden=stopped || !free || !available
        $('peerIncoming').hidden=stopped || !available || (!free && state!=='inviting')
        $('inputLabel').textContent=host?'Guest reply':'Join with an invitation'
        $('join').hidden=host
        $('accept').hidden=$('acceptHelp').hidden=!host
        for (const key of ['invite','join','accept']) $(key).disabled=busy || stopped
        $('peerOutgoing').hidden=!code
        $('codeLabel').textContent=host?'Invitation for the guest':'Reply for the host'
        if ($('peerCode').value!==code) $('copyStatus').textContent=''
        $('peerCode').value=code
        $('peerButtons').hidden=free
        $('shareHelp').hidden=$('share').hidden=role!=='guest' || (!ready && !sharing)
        $('share').textContent=sharing?'Pause sharing':'Share movement'
        $('share').classList.toggle('live',sharing)
        $('leave').textContent=host?'Revoke invitation':'Disconnect'
        updateBadge()
    }
    peer=new Peer(changed)
    function clearEntry() {
        for (const name of ['peerInput','iceServer','iceUser','icePassword']) $(name).value=''
        if (stopped) $('relay').checked=false
        $('icePanel').open=$('relay').checked
    }
    async function connect(action) {
        if (busy || stopped) return
        const current=++operation
        $('peerError').textContent=''
        busy=true
        try {
            const input=$('peerInput').value.trim()
            const ice=action==='accept'?null:iceSettings($('iceServer').value,$('iceUser').value,
                $('icePassword').value,$('relay').checked)
            if (action!=='invite' && !input) throw Error('Paste a connection code first.')
            $('peerInput').value=''
            if (action==='accept' && second) await peer.accept(input)
            else {
                const setup=action==='invite' && second?peer.invite(ice):peer.join(input,ice)
                if (peer.role) clearEntry()
                await setup
            }
        } catch (error) {
            if (current===operation) $('peerError').textContent=error.message
        } finally {
            if (current===operation) {
                busy=false
                changed()
            }
        }
    }
    for (const key of ['invite','join','accept']) $(key).onclick=()=>connect(key)
    $('copyPeer').onclick=async()=>{
        const current=operation,code=peer.code
        if (!code) return
        try {
            await navigator.clipboard.writeText(code)
            if (current===operation && code===peer.code) $('copyStatus').textContent='Copied. Send this code privately.'
        } catch {
            if (current!==operation || code!==peer.code) return
            $('peerCode').select()
            $('copyStatus').textContent='Copy the selected code and send it privately.'
        }
    }
    function close() {
        operation++
        busy=false
        clearEntry()
        $('peerError').textContent=''
        peer.close()
        changed()
    }
    $('leave').onclick=close
    $('share').onclick=()=>{
        $('peerError').textContent=''
        try {peer.share(!peer.sharing)}
        catch (error) {$('peerError').textContent=error.message}
        changed()
    }
    changed()
    return {
        shutdown() {
            stopped=true
            close()
        },
        tick:updateBadge,
        receive(slot) {
            if (slot!==second || slot.source!=='remote') return null
            const packet=peer.read()
            return packet?unpackMotion(slot,packet):null
        },
        send(slot,values) {
            if (slot===slots[0] && peer.sharing)
                peer.send(values && !slot.away?packMotion(slot,values):null)
        },
    }
}
