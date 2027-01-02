//! Scanners and doors. A new device is one more `Scanner` or `Door`, and nothing else changes.

use std::io::{BufRead, Read};
use std::time::Duration;

use anyhow::{Context, bail};

/// Something that reads codes and cards.
pub trait Scanner: Send {
    fn name(&self) -> String;
    /// Waits for the next scan. None means there will be no more.
    fn next(&mut self) -> anyhow::Result<Option<String>>;
}

/// Something that opens.
pub trait Door: Send {
    fn name(&self) -> String;
    fn open(&mut self) -> anyhow::Result<()>;
}

/// Longer than any code Harbor writes.
const LONGEST: usize = 400;

/// A scanner that types what it reads and presses Enter, which is how most of them come out of the box.
pub struct Keyboard<R>(pub R);

impl<R: BufRead + Send> Scanner for Keyboard<R> {
    fn name(&self) -> String {
        "Keyboard scanner".into()
    }
    fn next(&mut self) -> anyhow::Result<Option<String>> {
        loop {
            let mut line = String::new();
            if self.0.read_line(&mut line)? == 0 {
                return Ok(None);
            }
            let text = line.trim();
            if !text.is_empty() && text.len() <= LONGEST {
                return Ok(Some(text.into()));
            }
        }
    }
}

/// A scanner on a serial port. It ends each scan with a new line.
pub struct Serial {
    path: String,
    speed: u32,
    port: Option<Box<dyn serialport::SerialPort>>,
}

impl Serial {
    pub fn new(path: &str, speed: u32) -> Self {
        Self { path: path.into(), speed, port: None }
    }
}

impl Scanner for Serial {
    fn name(&self) -> String {
        format!("Scanner on {}", self.path)
    }
    fn next(&mut self) -> anyhow::Result<Option<String>> {
        let port = match &mut self.port {
            Some(port) => port,
            empty => empty.insert(
                serialport::new(&self.path, self.speed).timeout(Duration::from_secs(3600)).open().with_context(|| format!("{} cannot be opened", self.path))?,
            ),
        };
        let line = read_line(port);
        if line.is_err() {
            // Pulled out and put back, the port has to be opened again.
            self.port = None;
        }
        line.map(Some)
    }
}

fn read_line(port: &mut dyn Read) -> anyhow::Result<String> {
    let (mut line, mut byte) = (Vec::new(), [0u8; 1]);
    loop {
        match port.read(&mut byte) {
            Ok(0) => bail!("the scanner was unplugged"),
            Ok(_) if matches!(byte[0], b'\r' | b'\n') => {
                let text = String::from_utf8_lossy(&line).trim().to_string();
                line.clear();
                if !text.is_empty() {
                    return Ok(text);
                }
            }
            Ok(_) if line.len() < LONGEST => line.push(byte[0]),
            Ok(_) => line.clear(),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// A door that only says it opened, to try things out with.
#[derive(Default)]
pub struct Simulated {
    pub opened: usize,
}

impl Door for Simulated {
    fn name(&self) -> String {
        "Simulated door".into()
    }
    fn open(&mut self) -> anyhow::Result<()> {
        self.opened += 1;
        println!("The door is open.");
        Ok(())
    }
}

/// `keyboard`, or `serial:/dev/ttyACM0` with `@115200` for another speed than 9600.
pub fn scanner(text: &str) -> anyhow::Result<Box<dyn Scanner>> {
    if text == "keyboard" {
        return Ok(Box::new(Keyboard(std::io::BufReader::new(std::io::stdin()))));
    }
    let Some(port) = text.strip_prefix("serial:") else { bail!("{text} is not a scanner. Use keyboard or serial:/dev/ttyACM0") };
    let (path, speed) = match port.rsplit_once('@') {
        Some((path, speed)) => (path, speed.parse().context("the speed is not a number")?),
        None => (port, 9600),
    };
    Ok(Box::new(Serial::new(path, speed)))
}

pub fn door(text: &str) -> anyhow::Result<Option<Box<dyn Door>>> {
    match text {
        "none" => Ok(None),
        "simulated" => Ok(Some(Box::new(Simulated::default()))),
        _ => bail!("{text} is not a door. Use simulated or none"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanners_give_whole_lines() {
        let mut keyboard = Keyboard(std::io::Cursor::new("\n  TW0007 \r\nTW0008"));
        assert_eq!(keyboard.next().unwrap().as_deref(), Some("TW0007"));
        assert_eq!(keyboard.next().unwrap().as_deref(), Some("TW0008"));
        assert_eq!(keyboard.next().unwrap(), None);
        let long = "x".repeat(500);
        let mut serial = std::io::Cursor::new(format!("\r\nTW0009\r\n{long}\nTW0010\r"));
        assert_eq!(read_line(&mut serial).unwrap(), "TW0009");
        assert!(read_line(&mut serial).unwrap().len() <= 100);
        assert_eq!(read_line(&mut serial).unwrap(), "TW0010");
        assert!(read_line(&mut serial).is_err());
        assert!(scanner("serial:/dev/ttyACM0@fast").is_err() && scanner("camera").is_err() && door("gate").is_err());
        assert_eq!(scanner("serial:COM3@115200").unwrap().name(), "Scanner on COM3");
    }
}
