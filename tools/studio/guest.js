import {Peer} from './peer.js'
import {packMotion,unpackMotion} from './remote_motion.js'

const $=id=>document.getElementById(id)
const badge={
    idle:'Off',creating:'Preparing',inviting:'Inviting',replying:'Reply ready',
    connecting:'Connecting',interrupted:'Reconnecting',closed:'Off',failed:'Offline',
}
const coded=(code,message)=>Object.assign(Error(message),{code})
// Whether a camera, a microphone, a tracker or a gamepad moves this performer: that is the person's own movement.
export const personal=slot=>['device','external','pad'].includes(slot.source) ||
    ['starting','live'].includes(slot.device.summary().state)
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

// preset: the relay the Studio was started with. What a person enters here comes first.
export function guestPanel(slots,setSource,preset) {
    const second=slots[1]
    const available=typeof RTCPeerConnection==='function'
    let peer,operation=0,busy=false,stopped=false
    // lent: an agent shares performer 1. It may lend its own avatar, never the person's movement.
    let lent=false,settle=()=>{},byAgent=false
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
        settle()
    }
    peer=new Peer(changed)
    function clearEntry() {
        for (const name of ['peerInput','iceServer','iceUser','icePassword']) $(name).value=''
        if (stopped) $('relay').checked=false
        $('icePanel').open=$('relay').checked
    }
    async function connect(action,input) {
        if (busy || stopped) throw coded('busy','Wait for the current connection step.')
        const current=++operation
        $('peerError').textContent=''
        busy=true
        try {
            const entered=[$('iceServer').value,$('iceUser').value,$('icePassword').value,$('relay').checked]
            const {url,user,password,relay}=preset??{}
            const ice=action==='accept'?null:
                iceSettings(...(preset && !entered.some(Boolean)?[url,user,password,relay]:entered))
            if (action!=='invite' && !input) throw coded('invalid_argument','Paste a connection code first.')
            $('peerInput').value=''
            if (action==='accept') await peer.accept(input)
            else {
                const setup=action==='invite' && second?peer.invite(ice):peer.join(input,ice)
                if (peer.role) clearEntry()
                await setup
            }
        } catch (error) {
            if (current===operation) $('peerError').textContent=error.message
            throw error
        } finally {
            if (current===operation) {
                busy=false
                changed()
            }
        }
        if (current!==operation || !peer.role) throw coded('cancelled',peer.message||'The connection was closed.')
        return peer.code
    }
    // A reply is accepted before the two desks have found each other.
    function connected() {
        return new Promise((resolve,reject)=>{
            settle=()=>{
                if (peer.state==='connecting') return
                settle=()=>{}
                if (peer.state==='connected') resolve()
                else reject(coded(peer.state==='closed'?'cancelled':'operation_failed',peer.message))
            }
            settle()
        })
    }
    function share(on) {
        if (on && (peer.role!=='guest' || peer.state!=='connected'))
            throw coded('not_ready','Join an invitation and wait for the connection first.')
        $('peerError').textContent=''
        peer.share(on)
        changed()
    }
    for (const key of ['invite','join','accept'])
        $(key).onclick=()=>{
            byAgent=false
            connect(key,$('peerInput').value.trim()).catch(()=>{}) // The panel shows it.
        }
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
        lent=false
        try {share(!peer.sharing)}
        catch (error) {$('peerError').textContent=error.message}
    }
    changed()
    return {
        shutdown() {
            stopped=true
            close()
        },
        tick:updateBadge,
        get message() {return peer.message},
        summary() {
            const {state,role,sharing}=peer
            return {state,role,quality:['connected','interrupted'].includes(state)?peer.quality:null,sharing}
        },
        async invite() {
            if (!second) throw coded('not_ready','Open the Studio with two performers to invite a guest.')
            if (peer.role) throw coded('already_active','Disconnect the current guest link first.')
            byAgent=true
            return connect('invite')
        },
        async join(code) {
            if (peer.role) throw coded('already_active','Disconnect the current guest link first.')
            byAgent=true
            return connect('join',code)
        },
        async accept(code) {
            if (!second) throw coded('not_ready','Open the Studio with two performers to accept a guest.')
            await connect('accept',code)
            await connected()
        },
        // Give up a link that an agent began and that is not connected yet.
        abandon() {
            if (byAgent && ['creating','inviting','replying','connecting'].includes(peer.state)) close()
        },
        share() {
            share(true)
            lent=true
        },
        pause:()=>share(false),
        close,
        receive(slot) {
            if (slot!==second || slot.source!=='remote') return null
            const packet=peer.read()
            return packet?unpackMotion(slot,packet):null
        },
        send(slot,values) {
            if (slot!==slots[0] || !peer.sharing) return
            if (lent && personal(slot)) return share(false)
            peer.send(values && !slot.away?packMotion(slot,values):null)
        },
    }
}
