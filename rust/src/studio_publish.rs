//! The Studio publisher for RTMP and RTMPS. Send each serialized RTMP packet in
//! one write even when the peer starts with small chunks. FFmpeg still encodes both tracks.
use rml_rtmp::handshake::{Handshake, HandshakeProcessResult, PeerType};
use rml_rtmp::sessions::{
    ClientSession, ClientSessionConfig, ClientSessionEvent as Event, ClientSessionResult as Reply, PublishRequestType,
    StreamMetadata,
};
use rml_rtmp::time::RtmpTimestamp;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde::Deserialize;
use std::io::{BufRead, Read, Write};
use std::net::{Ipv6Addr, Shutdown, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const TIMEOUT: Duration = Duration::from_secs(4);

// The host can show a certificate failure without leaking the server name or stream key.
pub fn exit_code(error: &(dyn std::error::Error + 'static)) -> i32 {
    let tls = error
        .downcast_ref::<rustls::Error>()
        .or_else(|| error.downcast_ref::<std::io::Error>()?.get_ref()?.downcast_ref::<rustls::Error>());
    match tls {
        Some(rustls::Error::InvalidCertificate(_) | rustls::Error::NoCertificatesPresented) => 3,
        _ => 1,
    }
}

#[derive(Deserialize)]
struct Destination {
    server: String,
    key: String,
    height: u32,
}

impl Destination {
    fn read(mut input: impl BufRead) -> Result<Self> {
        let mut line = Vec::new();
        input.by_ref().take(8192).read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") {
            return Err("missing publisher settings".into());
        }
        let target: Self = serde_json::from_slice(&line)?;
        if !matches!(target.height, 540 | 1080) || target.key.is_empty() || target.key.len() > 1024 {
            return Err("invalid publisher settings".into());
        }
        Ok(target)
    }

    fn endpoint(&self) -> Result<Endpoint<'_>> {
        let (scheme, url) = self.server.split_once("://").ok_or("missing protocol")?;
        let (authority, app) = url.split_once('/').ok_or("missing application")?;
        let secure = scheme.eq_ignore_ascii_case("rtmps");
        if (!secure && !scheme.eq_ignore_ascii_case("rtmp"))
            || app.is_empty()
            || authority.contains('@')
            || self.server.contains(['?', '#', '\\'])
        {
            return Err("invalid RTMP endpoint".into());
        }
        let (host, tail) = if let Some(address) = authority.strip_prefix('[') {
            let (ip, rest) = address.split_once(']').ok_or("missing IPv6 bracket")?;
            ip.parse::<Ipv6Addr>()?;
            (ip, rest)
        } else {
            authority.split_at(authority.find(':').unwrap_or(authority.len()))
        };
        if host.is_empty() || host.contains(['[', ']']) {
            return Err("missing or invalid hostname".into());
        }
        let port = if tail.is_empty() {
            if secure {
                443
            } else {
                1935
            }
        } else {
            tail.strip_prefix(':').ok_or("invalid port")?.parse::<u16>()?
        };
        if port == 0 {
            return Err("invalid port".into());
        }
        Ok(Endpoint { host, port, app, secure })
    }
}

#[derive(Debug, PartialEq)]
struct Endpoint<'a> {
    host: &'a str,
    port: u16,
    app: &'a str,
    secure: bool,
}

enum Transport {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Transport {
    fn connect(endpoint: &Endpoint<'_>) -> Result<Self> {
        let socket = (endpoint.host, endpoint.port)
            .to_socket_addrs()?
            .find_map(|addr| TcpStream::connect_timeout(&addr, TIMEOUT).ok())
            .ok_or("cannot connect to RTMP server")?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        if !endpoint.secure {
            return Ok(Self::Plain(socket));
        }
        // Use the original DNS name or IP for verification, never a resolved address.
        let name = ServerName::try_from(endpoint.host.to_owned())?;
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        if roots.is_empty() {
            return Err(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer).into());
        }
        let config = ClientConfig::builder_with_provider(rustls::crypto::aws_lc_rs::default_provider().into())
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let client = ClientConnection::new(config.into(), name)?;
        Ok(Self::Tls(Box::new(StreamOwned::new(client, socket))))
    }

    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(socket) => socket,
            Self::Tls(stream) => stream.get_ref(),
        }
    }

    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.read(buf),
            Self::Tls(stream) => stream.read(buf),
        }
    }

    fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Plain(socket) => socket.write_all(bytes),
            Self::Tls(stream) => {
                stream.write_all(bytes)?;
                // Report progress only after the encrypted records leave the TLS buffer.
                stream.flush()
            }
        }
    }

    fn finish(&mut self) -> Result<()> {
        let socket = match self {
            Self::Plain(socket) => socket,
            Self::Tls(stream) => {
                stream.conn.send_close_notify();
                stream.flush()?;
                stream.get_mut()
            }
        };
        // No more application data is needed. Drain the underlying socket on both paths.
        drain_replies(socket)
    }
}

struct Publisher {
    socket: Transport,
    session: ClientSession,
}

impl Publisher {
    fn connect(target: Destination) -> Result<Self> {
        let endpoint = target.endpoint()?;
        let mut socket = Transport::connect(&endpoint)?;
        let deadline = Instant::now() + TIMEOUT;
        let mut handshake = Handshake::new(PeerType::Client);
        socket.write_all(&handshake.generate_outbound_p0_and_p1()?)?;
        let mut buf = [0; 8192];
        let leftover = loop {
            let n = read_setup(&mut socket, &mut buf, deadline)?;
            match handshake.process_bytes(&buf[..n])? {
                HandshakeProcessResult::InProgress { response_bytes } => socket.write_all(&response_bytes)?,
                HandshakeProcessResult::Completed { response_bytes, remaining_bytes } => {
                    socket.write_all(&response_bytes)?;
                    break remaining_bytes;
                }
            }
        };
        let mut config = ClientSessionConfig::new();
        config.tc_url = Some(target.server.clone());
        config.chunk_size = 4096;
        let (mut session, mut replies) = ClientSession::new(config)?;
        replies.push(session.request_connection(endpoint.app.to_owned())?);
        let mut publisher = Self { socket, session };
        for reply in replies {
            publisher.send(reply)?;
        }
        let mut key = Some(target.key);
        let mut published = publisher.control(&leftover, &mut key)?;
        while !published {
            let n = read_setup(&mut publisher.socket, &mut buf, deadline)?;
            published = publisher.control(&buf[..n], &mut key)?;
        }
        Ok(publisher)
    }

    fn send(&mut self, reply: Reply) -> Result<()> {
        if let Reply::OutboundResponse(packet) = reply {
            self.socket.write_all(&packet.bytes)?;
        }
        Ok(())
    }

    fn control(&mut self, bytes: &[u8], key: &mut Option<String>) -> Result<bool> {
        let mut publish = false;
        let mut accepted = false;
        for reply in self.session.handle_input(bytes)? {
            match reply {
                Reply::RaisedEvent(Event::ConnectionRequestAccepted) => publish = true,
                Reply::RaisedEvent(Event::PublishRequestAccepted) => accepted = true,
                Reply::RaisedEvent(Event::ConnectionRequestRejected { .. }) => return Err("connection rejected".into()),
                Reply::RaisedEvent(Event::UnhandleableOnStatusCode { code })
                    if matches!(
                        code.as_str(),
                        "NetStream.Publish.BadName"
                            | "NetStream.Publish.Denied"
                            | "NetStream.Publish.Error"
                            | "NetStream.Publish.Failed"
                            | "NetConnection.Connect.Closed"
                    ) =>
                {
                    return Err("publisher rejected".into());
                }
                other => self.send(other)?,
            }
        }
        // Flush the library's acknowledgements and chunk size before requesting the stream.
        if publish {
            let key = key.take().ok_or("unexpected second connect")?;
            let request = self.session.request_publishing(key, PublishRequestType::Live)?;
            self.send(request)?;
        }
        Ok(accepted)
    }

    fn poll(&mut self) -> Result<()> {
        // Respond to pings and acknowledgements without blocking media on a quiet peer.
        let mut buf = [0; 8192];
        self.socket.tcp().set_nonblocking(true)?;
        let result = self.socket.read(&mut buf);
        self.socket.tcp().set_nonblocking(false)?;
        match result {
            Ok(0) => return Err("RTMP peer disconnected".into()),
            Ok(n) => {
                self.control(&buf[..n], &mut None)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        for packet in self.session.stop_publishing()? {
            self.send(packet)?;
        }
        self.socket.finish()
    }
}

fn drain_replies(socket: &mut TcpStream) -> Result<()> {
    // Unread acknowledgements can reset TCP and discard the last pictures. macOS can
    // reject changes to SO_RCVTIMEO once the peer has sent its last reply and FIN.
    socket.set_nonblocking(true)?;
    socket.shutdown(Shutdown::Write)?;
    let deadline = Instant::now() + Duration::from_millis(200);
    let mut buf = [0; 8192];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match socket.read(&mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(left.min(Duration::from_millis(2)));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    Ok(())
}

fn read_setup(socket: &mut Transport, buf: &mut [u8], deadline: Instant) -> Result<usize> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err("RTMP setup timeout".into());
    }
    socket.tcp().set_read_timeout(Some(left))?;
    let n = socket.read(buf)?;
    if n == 0 {
        return Err("RTMP setup interrupted".into());
    }
    Ok(n)
}

// The only input is Studio's H.264/AAC FLV muxer. Parse complete tags and retain the
// extended timestamp byte. Never expose a partial frame as sent.
struct Tag {
    kind: u8,
    timestamp: u32,
    payload: Vec<u8>,
}

fn header(mut input: impl Read, height: u32) -> Result<StreamMetadata> {
    let mut header = [0; 13];
    input.read_exact(&mut header)?;
    if &header[..4] != b"FLV\x01" || !matches!(header[4], 1 | 5) || header[5..] != [0, 0, 0, 9, 0, 0, 0, 0] {
        return Err("invalid FLV header".into());
    }
    let mut metadata = StreamMetadata::new();
    metadata.video_width = Some(height * 16 / 9);
    metadata.video_height = Some(height);
    metadata.video_frame_rate = Some(30.);
    metadata.video_codec_id = Some(7);
    if header[4] & 4 != 0 {
        metadata.audio_codec_id = Some(10);
        metadata.audio_sample_rate = Some(48_000);
    }
    Ok(metadata)
}

fn read_tag(mut input: impl BufRead) -> Result<Option<Tag>> {
    if input.fill_buf()?.is_empty() {
        return Ok(None);
    }
    let mut head = [0; 11];
    input.read_exact(&mut head)?;
    let size = u32::from_be_bytes([0, head[1], head[2], head[3]]);
    if size == 0 || size > 4 * 1024 * 1024 || !matches!(head[0], 8 | 9 | 18) || head[8..] != [0, 0, 0] {
        return Err("invalid FLV tag".into());
    }
    let mut payload = vec![0; size as usize];
    input.read_exact(&mut payload)?;
    let mut previous = [0; 4];
    input.read_exact(&mut previous)?;
    if u32::from_be_bytes(previous) != size + 11 {
        return Err("invalid FLV tag length".into());
    }
    Ok(Some(Tag { kind: head[0], timestamp: u32::from_be_bytes([head[7], head[4], head[5], head[6]]), payload }))
}

pub fn run(mut input: impl BufRead, mut progress: impl Write) -> Result<()> {
    let target = Destination::read(&mut input)?;
    let height = target.height;
    let mut publisher = Publisher::connect(target)?;
    let metadata = header(&mut input, height)?;
    let packet = publisher.session.publish_metadata(&metadata)?;
    publisher.send(packet)?;
    let mut total = 13_u64;
    while let Some(tag) = read_tag(&mut input)? {
        publisher.poll()?;
        total += tag.payload.len() as u64 + 15;
        let time = RtmpTimestamp::new(tag.timestamp);
        let packet = match tag.kind {
            8 => publisher.session.publish_audio_data(tag.payload.into(), time, false)?,
            9 => publisher.session.publish_video_data(tag.payload.into(), time, false)?,
            _ => continue, // The encoder's script data is represented by the metadata above.
        };
        publisher.send(packet)?;
        writeln!(progress, "{total}")?;
        progress.flush()?;
    }
    publisher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rml_rtmp::chunk_io::ChunkDeserializer;
    use rml_rtmp::messages::RtmpMessage;
    use rml_rtmp::sessions::{
        ServerSession, ServerSessionConfig, ServerSessionEvent as Incoming, ServerSessionResult as Response,
    };
    use std::collections::VecDeque;
    use std::net::TcpListener;
    use std::thread;

    const FLV: &[u8] = b"FLV\x01\x05\0\0\0\x09\0\0\0\0";

    fn tag(kind: u8, time: u32, payload: &[u8]) -> Vec<u8> {
        let len = payload.len() as u32;
        let mut bytes = vec![kind];
        bytes.extend(&len.to_be_bytes()[1..]);
        bytes.extend(time.rotate_left(8).to_be_bytes());
        bytes.extend([0; 3]);
        bytes.extend(payload);
        bytes.extend((len + 11).to_be_bytes());
        bytes
    }

    #[test]
    fn selects_transport_and_checks_default_ports_and_ipv6() {
        for (server, host, port, secure) in [
            ("rtmp://localhost/live", "localhost", 1935, false),
            ("RTMP://[::1]/live", "::1", 1935, false),
            ("rtmp://[::1]:2323/live", "::1", 2323, false),
            ("rtmps://localhost/live", "localhost", 443, true),
            ("RTMPS://[::1]:8443/live", "::1", 8443, true),
            ("rtmps://127.0.0.1:1935/live", "127.0.0.1", 1935, true),
        ] {
            let target = Destination { server: server.into(), key: "token".into(), height: 540 };
            assert_eq!(target.endpoint().unwrap(), Endpoint { host, port, app: "live", secure });
        }
        for server in [
            "http://test/live",
            "rtmps://user@test/live",
            "rtmps://[test]/live",
            "rtmps://[::1]abc/live",
            "rtmps://test:0/live",
            "rtmps://test:65536/live",
            "rtmps://:1935/live",
            "rtmps://test:/live",
        ] {
            let target = Destination { server: server.into(), key: "token".into(), height: 540 };
            assert!(target.endpoint().is_err());
        }
        assert!(Destination::read(&b"{}"[..]).is_err());
        assert!(Destination::read(&[b' '; 8192][..]).is_err());
    }

    #[test]
    fn validates_the_header_and_every_tag_before_reporting_progress() {
        let mut data = FLV.to_vec();
        assert_eq!(header(&data[..], 1080).unwrap().audio_sample_rate, Some(48000));
        data[4] = 1;
        let video = header(&data[..], 540).unwrap();
        assert_eq!((video.video_width, video.audio_codec_id), (Some(960), None));
        data[12] = 1;
        assert!(header(&data[..], 540).is_err());
        let mut bytes = tag(9, 0x12345678, b"image");
        assert_eq!(read_tag(&bytes[..]).unwrap().unwrap().timestamp, 0x12345678);
        assert!(read_tag(&bytes[..0]).unwrap().is_none());
        for n in 1..bytes.len() {
            assert!(read_tag(&bytes[..n]).is_err());
        }
        *bytes.last_mut().unwrap() ^= 1;
        assert!(read_tag(&bytes[..]).is_err());
        assert!(read_tag(&tag(7, 0, b"unknown")[..]).is_err());
        assert!(read_tag(&b"\x09\xff\xff\xff\0\0\0\0\0\0\0"[..]).is_err());
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Trial {
        BothTracks,
        VideoOnly,
        Reject,
    }

    // This peer deliberately uses a smaller chunk size than the publisher.
    fn receive(listener: TcpListener, trial: Trial) -> Result<()> {
        let reject = trial == Trial::Reject;
        let (mut socket, _) = listener.accept()?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        let mut h = Handshake::new(PeerType::Server);
        let mut buf = [0; 8192];
        let mut data = loop {
            let n = socket.read(&mut buf)?;
            if n == 0 {
                return Err("missing handshake".into());
            }
            match h.process_bytes(&buf[..n])? {
                HandshakeProcessResult::InProgress { response_bytes } => socket.write_all(&response_bytes)?,
                HandshakeProcessResult::Completed { response_bytes, remaining_bytes } => {
                    socket.write_all(&response_bytes)?;
                    break remaining_bytes;
                }
            }
        };
        let mut cfg = ServerSessionConfig::new();
        cfg.chunk_size = 128;
        let (mut server, first) = ServerSession::new(cfg)?;
        let mut tasks = VecDeque::from(first);
        let mut wire = ChunkDeserializer::new();
        let (mut chunk, mut metadata, mut ping) = (0, false, false);
        let mut rejected = false;
        let mut received = Vec::new();
        loop {
            // ServerSession applies SetChunkSize internally without raising an event.
            let mut pending = data.as_slice();
            while let Some(message) = wire.get_next_message(pending)? {
                pending = &[];
                if let RtmpMessage::SetChunkSize { size } = message.to_rtmp_message()? {
                    chunk = size;
                    wire.set_max_chunk_size(size as usize)?;
                }
            }
            tasks.extend(server.handle_input(&data)?);
            while let Some(task) = tasks.pop_front() {
                match task {
                    Response::OutboundResponse(packet) => socket.write_all(&packet.bytes)?,
                    Response::RaisedEvent(event) => match event {
                        Incoming::ConnectionRequested { request_id, app_name } => {
                            assert_eq!(app_name, "studio/live");
                            if reject {
                                tasks.extend(server.reject_request(
                                    request_id,
                                    "NetConnection.Connect.Rejected",
                                    "refused",
                                )?);
                                rejected = true;
                            } else {
                                tasks.extend(server.accept_request(request_id)?);
                            }
                        }
                        Incoming::PublishStreamRequested { request_id, stream_key, .. } => {
                            assert!(!reject);
                            assert_eq!(stream_key, "local-test");
                            let (packet, _) = server.send_ping_request()?;
                            socket.write_all(&packet.bytes)?;
                            tasks.extend(server.accept_request(request_id)?);
                        }
                        Incoming::PingResponseReceived { .. } => ping = true,
                        Incoming::StreamMetadataChanged { metadata: m, .. } => {
                            assert_eq!((m.video_width, m.video_height), (Some(1920), Some(1080)));
                            assert_eq!(m.audio_codec_id, (trial == Trial::BothTracks).then_some(10));
                            metadata = true;
                        }
                        Incoming::AudioDataReceived { timestamp, data, .. } => {
                            received.push((8, timestamp.value, data.to_vec()))
                        }
                        Incoming::VideoDataReceived { timestamp, data, .. } => {
                            received.push((9, timestamp.value, data.to_vec()));
                            if trial == Trial::VideoOnly && received.len() == 1 {
                                // The sender can reach EOF while the peer is still writing control data.
                                let (packet, _) = server.send_ping_request()?;
                                socket.write_all(&packet.bytes)?;
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            match socket.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => data = buf[..n].to_vec(),
                // Windows may reset the socket when the client closes after the rejection.
                Err(e) if rejected && e.kind() == std::io::ErrorKind::ConnectionReset => break,
                Err(e) => return Err(e.into()),
            }
        }
        if reject {
            assert!(rejected && received.is_empty() && !metadata);
            return Ok(());
        }
        assert!(ping && metadata);
        assert_eq!(chunk, 4096);
        if trial == Trial::VideoOnly {
            assert_eq!(received.len(), 32);
            for (i, (kind, time, data)) in received.iter().enumerate() {
                assert_eq!((*kind, *time), (9, (i as u32) * 33));
                assert_eq!(data, &vec![i as u8; 32768]);
            }
            return Ok(());
        }
        assert_eq!(received.len(), 2);
        assert_eq!((received[0].0, received[0].1), (9, 35));
        assert!(received[0].2 == [7; 17000]);
        assert_eq!(received[1], (8, 51, b"audio".to_vec()));
        Ok(())
    }

    #[test]
    fn drains_a_final_reply_followed_by_eof_after_the_last_write() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let peer = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(TIMEOUT)).unwrap();
            // Wait for the publisher's FIN, then send more than one read buffer and close.
            assert_eq!(socket.read(&mut [0]).unwrap(), 0);
            socket.write_all(&[1; 16384]).unwrap();
        });
        drain_replies(&mut client).unwrap();
        peer.join().unwrap();
        assert_eq!(client.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn publishes_both_tracks_in_order_and_reports_complete_bytes_to_the_host() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("rtmp://{}/studio/live", listener.local_addr().unwrap());
        let peer = thread::spawn(move || receive(listener, Trial::BothTracks).unwrap());
        let config = serde_json::json!({"server":server,"key":"local-test","height":1080});
        let mut media = FLV.to_vec();
        media.extend(tag(18, 0, b"metadata"));
        media.extend(tag(9, 35, &[7; 17000]));
        let first = media.len();
        media.extend(tag(8, 51, b"audio"));
        let input = [format!("{config}\n").as_bytes(), &media].concat();
        let mut progress = Vec::new();
        run(&input[..], &mut progress).unwrap();
        peer.join().unwrap();
        assert_eq!(progress, format!("{first}\n{}\n", media.len()).as_bytes());
    }

    #[test]
    fn a_video_only_burst_reaches_the_last_packet_with_control_traffic_at_close() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("rtmp://{}/studio/live", listener.local_addr().unwrap());
        let peer = thread::spawn(move || receive(listener, Trial::VideoOnly).unwrap());
        let config = serde_json::json!({"server":server,"key":"local-test","height":1080});
        let mut media = FLV.to_vec();
        media[4] = 1;
        for i in 0..32 {
            media.extend(tag(9, i * 33, &vec![i as u8; 32768]));
        }
        let input = [format!("{config}\n").as_bytes(), &media].concat();
        let mut progress = Vec::new();
        run(&input[..], &mut progress).unwrap();
        peer.join().unwrap();
        let progress = String::from_utf8(progress).unwrap();
        assert_eq!(progress.lines().count(), 32);
        assert_eq!(progress.lines().last().unwrap(), media.len().to_string());
    }

    #[test]
    fn a_rejected_connection_never_receives_media_or_reports_progress() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("rtmp://{}/studio/live", listener.local_addr().unwrap());
        let peer = thread::spawn(move || receive(listener, Trial::Reject).unwrap());
        let config = serde_json::json!({"server":server,"key":"quiet-key","height":540});
        let input = [format!("{config}\n").as_bytes(), FLV, &tag(9, 0, b"video")].concat();
        let mut progress = Vec::new();
        let error = run(&input[..], &mut progress).unwrap_err();
        peer.join().unwrap();
        assert!(progress.is_empty());
        assert_eq!(error.to_string(), "connection rejected");
        assert!(!error.to_string().contains("quiet-key"));
    }
}
