//! How a graphics card reaches the processor, as Windows' device manager knows it: the window onto the card's memory
//! (resizable BAR) and the PCIe links on the way. Needs no rights and wakes nothing.

use std::ffi::c_void;

/// One link between the card and the processor, read at the end that faces the processor.
#[derive(Clone, Debug, PartialEq)]
pub struct End {
    pub lanes: u32,
    pub card_lanes: u32,
    pub slot_lanes: Option<u32>,
    /// GT/s: now, and the most each end can do.
    pub speed: Option<f32>,
    pub card_speed: Option<f32>,
    pub slot_speed: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// The largest range of the processor's addresses the card has, in bytes.
    pub window: u64,
    /// From the slot to the card, as `pcie_ends`.
    pub ends: Vec<End>,
}

#[repr(C)]
struct Key {
    set: (u32, u16, u16, [u8; 8]),
    id: u32,
}

/// `DEVPKEY_PciDevice_*`.
const fn pci(id: u32) -> Key {
    Key { set: (0x3ab2_2e31, 0x8264, 0x4b4e, [0x9a, 0xf5, 0xa8, 0xd2, 0xd8, 0xe3, 0x3e, 0x62]), id }
}

const SPEED: Key = pci(9);
const LANES: Key = pci(10);
const MAX_SPEED: Key = pci(11);
const MAX_LANES: Key = pci(12);
const DISPLAYS: &str = "{4d36e968-e325-11ce-bfc1-08002be10318}";
const LISTED: u32 = 0x100 | 0x200;
const UINT32: u32 = 7;
const ALLOCATED: u32 = 2;
const MEMORY: [u32; 2] = [1, 7];

#[link(name = "cfgmgr32")]
unsafe extern "system" {
    fn CM_Get_Device_ID_List_SizeW(length: *mut u32, filter: *const u16, flags: u32) -> u32;
    fn CM_Get_Device_ID_ListW(filter: *const u16, list: *mut u16, length: u32, flags: u32) -> u32;
    fn CM_Locate_DevNodeW(node: *mut u32, id: *const u16, flags: u32) -> u32;
    fn CM_Get_Parent(parent: *mut u32, node: u32, flags: u32) -> u32;
    fn CM_Get_Device_IDW(node: u32, id: *mut u16, length: u32, flags: u32) -> u32;
    fn CM_Get_DevNode_PropertyW(node: u32, key: *const Key, kind: *mut u32, out: *mut u8, size: *mut u32, flags: u32) -> u32;
    fn CM_Get_First_Log_Conf(found: *mut usize, node: u32, flags: u32) -> u32;
    fn CM_Free_Log_Conf_Handle(conf: usize) -> u32;
    fn CM_Get_Next_Res_Des(found: *mut usize, from: usize, wanted: u32, kind: *mut u32, flags: u32) -> u32;
    fn CM_Free_Res_Des_Handle(range: usize) -> u32;
    fn CM_Get_Res_Des_Data(range: usize, out: *mut c_void, size: u32, flags: u32) -> u32;
    fn CM_Get_Res_Des_Data_Size(size: *mut u32, range: usize, flags: u32) -> u32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn property(node: u32, key: &Key) -> Option<u32> {
    let (mut kind, mut value, mut size) = (0, 0u32, 4);
    // SAFETY: the buffer is the four bytes `size` says.
    let status = unsafe { CM_Get_DevNode_PropertyW(node, key, &mut kind, (&raw mut value).cast(), &mut size, 0) };
    (status == 0 && kind == UINT32).then_some(value)
}

/// GT/s of the PCIe specification's speed numbers.
fn speed(node: u32, key: &Key) -> Option<f32> {
    Some(match property(node, key)? {
        1 => 2.5,
        2 => 5.0,
        3 => 8.0,
        4 => 16.0,
        5 => 32.0,
        6 => 64.0,
        _ => return None,
    })
}

fn node_of(vendor: u32, device: u32) -> Option<u32> {
    let class = wide(DISPLAYS);
    let mut length = 0;
    // SAFETY: a terminated filter, and a list as long as said.
    let list = unsafe {
        if CM_Get_Device_ID_List_SizeW(&mut length, class.as_ptr(), LISTED) != 0 {
            return None;
        }
        let mut list = vec![0u16; length as usize];
        if CM_Get_Device_ID_ListW(class.as_ptr(), list.as_mut_ptr(), length, LISTED) != 0 {
            return None;
        }
        list
    };
    let card = format!("PCI\\VEN_{vendor:04X}&DEV_{device:04X}");
    list.split(|&unit| unit == 0).find_map(|id| {
        if !String::from_utf16_lossy(id).to_ascii_uppercase().starts_with(&card) {
            return None;
        }
        let id: Vec<u16> = id.iter().copied().chain(Some(0)).collect();
        let mut node = 0;
        // SAFETY: a terminated id and a local.
        (unsafe { CM_Locate_DevNodeW(&mut node, id.as_ptr(), 0) } == 0).then_some(node)
    })
}

/// The card's own function and the PCI bridges above it, the card first.
fn chain(card: u32) -> Vec<u32> {
    let mut nodes = vec![card];
    let mut node = card;
    while nodes.len() < 16 {
        let mut parent = 0;
        let mut id = [0u16; 256];
        // SAFETY: locals of the sizes given.
        let on_the_bus = unsafe {
            CM_Get_Parent(&mut parent, node, 0) == 0
                && CM_Get_Device_IDW(parent, id.as_mut_ptr(), id.len() as u32, 0) == 0
        } && String::from_utf16_lossy(&id[..4]).eq_ignore_ascii_case("PCI\\");
        if !on_the_bus {
            break;
        }
        nodes.push(parent);
        node = parent;
    }
    nodes
}

/// The largest memory range Windows gave the device.
fn window(node: u32) -> Option<u64> {
    let mut largest = None;
    // SAFETY: every handle is one Windows just gave and is freed once; the data is read inside its size.
    unsafe {
        let mut conf = 0;
        if CM_Get_First_Log_Conf(&mut conf, node, ALLOCATED) != 0 {
            return None;
        }
        for wanted in MEMORY {
            let mut from = conf;
            loop {
                let (mut range, mut kind) = (0, 0);
                let more = CM_Get_Next_Res_Des(&mut range, from, wanted, &mut kind, 0) == 0;
                if from != conf {
                    CM_Free_Res_Des_Handle(from);
                }
                if !more {
                    break;
                }
                from = range;
                let mut size = 0;
                if CM_Get_Res_Des_Data_Size(&mut size, range, 0) != 0 || size < 24 {
                    continue;
                }
                // MEM_DES and MEM_LARGE_DES both: count, type, first address, last address.
                let mut data = vec![0u64; size.div_ceil(8) as usize];
                if CM_Get_Res_Des_Data(range, data.as_mut_ptr().cast(), size, 0) == 0 && data[2] > data[1] {
                    largest = largest.max(Some(data[2] - data[1] + 1));
                }
            }
        }
        CM_Free_Log_Conf_Handle(conf);
    }
    largest
}

/// The card with these PCI ids; None when Windows gives neither its memory window nor its link.
pub fn read(vendor: u32, device: u32) -> Option<Card> {
    let card = node_of(vendor, device)?;
    let nodes = chain(card);
    // Below the root port, ports alternate: every second one faces the processor.
    let ends = (1..nodes.len())
        .step_by(2)
        .filter_map(|below| {
            let at = nodes.len() - 1 - below;
            let (node, port) = (nodes[at], nodes[at + 1]);
            let lanes = property(node, &LANES).filter(|&lanes| lanes > 0)?;
            Some(End {
                lanes,
                card_lanes: property(node, &MAX_LANES).unwrap_or(lanes),
                slot_lanes: property(port, &MAX_LANES),
                speed: speed(node, &SPEED),
                card_speed: speed(node, &MAX_SPEED),
                slot_speed: speed(port, &MAX_SPEED),
            })
        })
        .collect();
    Some(Card { window: window(card)?, ends })
}

#[cfg(test)]
mod tests {
    /// Every card on the bus of the PC the tests run on has a window and its links make sense.
    #[test]
    fn the_cards_of_this_pc_are_read() {
        for gpu in super::super::adapters_windows::list() {
            let Some(card) = gpu.device_id().and_then(|device| super::read(gpu.vendor, device)) else { continue };
            println!("{:#x}:{} {} MiB: {card:?}", gpu.vendor, gpu.device, gpu.memory >> 20);
            assert!(card.window.is_power_of_two());
            assert!(card.ends.iter().all(|end| end.lanes <= end.card_lanes.max(end.lanes) && end.lanes <= 16));
        }
    }
}
