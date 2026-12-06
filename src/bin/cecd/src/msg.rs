//! CEC message encoding and decoding (HDMI 1.4b / CEC 2.0 opcodes we use).

pub const BROADCAST: u8 = 0xf;

#[derive(Debug, PartialEq)]
pub enum Message {
    UserControlPressed { from: u8, operand: u8 },
    UserControlReleased { from: u8 },
    GiveDevicePowerStatus { from: u8 },
    ReportPowerStatus { from: u8, on: bool },
    MenuRequest { from: u8, kind: u8 },
    RequestActiveSource,
    ActiveSource { address: u16 },
    Routing { address: u16 },
    SetStreamPath { address: u16 },
    Standby { from: u8 },
    Other { from: u8, opcode: u8 },
}

pub fn parse(m: &[u8]) -> Option<Message> {
    let header = *m.first()?;
    let from = header >> 4;
    let opcode = *m.get(1)?;
    Some(match opcode {
        0x44 => Message::UserControlPressed {
            from,
            operand: *m.get(2)?,
        },
        0x45 => Message::UserControlReleased { from },
        0x8f => Message::GiveDevicePowerStatus { from },
        0x90 => Message::ReportPowerStatus {
            from,
            on: *m.get(2)? == 0,
        },
        0x8d => Message::MenuRequest {
            from,
            kind: *m.get(2)?,
        },
        0x85 if header & 0xf == BROADCAST => Message::RequestActiveSource,
        0x82 if header & 0xf == BROADCAST => Message::ActiveSource {
            address: u16::from_be_bytes([*m.get(2)?, *m.get(3)?]),
        },
        0x80 | 0x81 if header & 0xf == BROADCAST => {
            let at = if opcode == 0x80 { 4 } else { 2 };
            Message::Routing {
                address: u16::from_be_bytes([*m.get(at)?, *m.get(at + 1)?]),
            }
        }
        0x86 if header == BROADCAST => Message::SetStreamPath {
            address: u16::from_be_bytes([*m.get(2)?, *m.get(3)?]),
        },
        0x36 => Message::Standby { from },
        _ => Message::Other { from, opcode },
    })
}

fn header(from: u8, to: u8) -> u8 {
    (from << 4) | (to & 0xf)
}

pub fn format_pa(pa: u16) -> String {
    format!(
        "{}.{}.{}.{}",
        pa >> 12,
        (pa >> 8) & 0xf,
        (pa >> 4) & 0xf,
        pa & 0xf
    )
}

pub fn image_view_on(me: u8) -> Vec<u8> {
    vec![header(me, 0), 0x04]
}

pub fn active_source(me: u8, pa: u16) -> Vec<u8> {
    vec![header(me, BROADCAST), 0x82, (pa >> 8) as u8, pa as u8]
}

pub fn standby(me: u8, to: u8) -> Vec<u8> {
    vec![header(me, to), 0x36]
}

pub fn user_control_pressed(me: u8, to: u8, key: u8) -> Vec<u8> {
    vec![header(me, to), 0x44, key]
}

pub fn user_control_released(me: u8, to: u8) -> Vec<u8> {
    vec![header(me, to), 0x45]
}

pub fn report_power_status(me: u8, to: u8, on: bool) -> Vec<u8> {
    vec![header(me, to), 0x90, if on { 0 } else { 1 }]
}

pub fn menu_status(me: u8, to: u8, active: bool) -> Vec<u8> {
    vec![header(me, to), 0x8e, if active { 0 } else { 1 }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_remote_key_from_tv() {
        assert_eq!(
            parse(&[0x04, 0x44, 0x01]),
            Some(Message::UserControlPressed {
                from: 0,
                operand: 0x01
            })
        );
        assert_eq!(parse(&[0x04]), None);
    }

    #[test]
    fn parses_the_tv_selecting_a_stream_path() {
        assert_eq!(
            parse(&[0x0f, 0x86, 0x10, 0]),
            Some(Message::SetStreamPath { address: 0x1000 })
        );
        assert_eq!(
            parse(&[0x1f, 0x86, 0x10, 0]),
            Some(Message::Other {
                from: 1,
                opcode: 0x86
            })
        );
        assert_eq!(parse(&[0x0f, 0x86, 0x10]), None);
    }

    #[test]
    fn one_touch_play_frames() {
        assert_eq!(image_view_on(4), vec![0x40, 0x04]);
        assert_eq!(active_source(4, 0x1000), vec![0x4f, 0x82, 0x10, 0x00]);
        assert_eq!(format_pa(0x1200), "1.2.0.0");
    }
}
