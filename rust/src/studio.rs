use crate::{error, evaluation, required_quad, Session};
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};

const MAX_LINE: u64 = 256 * 1024;

struct Performer {
    session: Session,
    cache: evaluation::DeformCache,
}

impl Performer {
    fn render(&mut self, request: &Value) -> Result<Vec<u8>, String> {
        let side = request["width"].as_u64().filter(|n| (1..=1080).contains(n))
            .ok_or("Invalid Studio frame size")? as u32;
        if request["height"].as_u64() != Some(u64::from(side)) {
            return Err("Studio renders square layers".into());
        }
        let bounds = required_quad(request, "bounds")?;
        let sections = self.session.document.inx_sections().ok_or("Studio requires INX or INP")?;
        let (model, geometry) = self.session.pose_scene(request, evaluation::evaluate_nodes, Some(&mut self.cache))?;
        let ambient = self.session.scene_ambient.map(|c| c as f32);
        self.session.inx_preview.render_rgba(&model, &geometry, &sections, [side; 2], bounds, ambient)
    }

    fn run(&mut self, request: &Value) -> (Value, Vec<u8>) {
        let response = match request["op"].as_str() {
            Some("render") => match self.render(request) {
                Ok(pixels) => return (json!({"succeeded":true,"result":{"bytes":pixels.len()}}), pixels),
                Err(reason) => error(&reason),
            },
            Some("open") => {
                self.cache = evaluation::DeformCache::default();
                self.session.handle_request(request)
            }
            Some("bounds" | "animation.seek" | "animation.reset") => self.session.handle_request(request),
            _ => error("Unsupported Studio operation"),
        };
        (response, Vec::new())
    }
}

/// A render response is one JSON header line followed by exactly result.bytes straight RGBA bytes.
pub fn serve(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut actor = Performer { session: Session::new(), cache: evaluation::DeformCache::default() };
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        if !line.ends_with(b"\n") {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Oversize or incomplete Studio request"));
        }
        let (response, pixels) = match serde_json::from_slice(&line) {
            Ok(request) => actor.run(&request),
            Err(_) => (error("Invalid Studio request"), Vec::new()),
        };
        writeln!(output, "{response}")?;
        output.write_all(&pixels)?;
        output.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_writes_and_recover_at_the_next_header() {
        let mut result = Vec::new();
        serve(&b"{\"op\":\"save\"}\n!\n{\"op\":\"render\",\"width\":4096}\n"[..], &mut result).unwrap();
        let responses: Vec<Value> = result.as_slice().lines().map(|s| serde_json::from_str(&s.unwrap()).unwrap()).collect();
        assert_eq!(responses.len(), 3);
        assert!(responses.iter().all(|r| r["succeeded"] == false));
        assert!(serve(vec![0; MAX_LINE as usize].as_slice(), io::sink()).is_err());
    }
}
