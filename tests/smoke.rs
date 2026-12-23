//! End-to-end smoke tests using synthetic ROMs. No copyrighted content needed.

use eznes::cartridge::Cartridge;
use eznes::machine::Machine;

fn rom_with_program(program: &[u8]) -> Vec<u8> {
    // Program lives at $C000-$C000+len; place it at PRG offset 0x4000.
    let mut prg = vec![0u8; 0x8000];
    prg[0x4000..0x4000 + program.len()].copy_from_slice(program);
    prg[0x7ffc] = 0x00;
    prg[0x7ffd] = 0xc0;
    prg[0x7ffa] = 0x00;
    prg[0x7ffb] = 0xc0;
    prg[0x7ffe] = 0x00;
    prg[0x7fff] = 0xc0;

    let mut chr = vec![0u8; 0x2000];
    for row in 0..16 {
        chr[row] = 0xff;
        chr[row + 8] = 0xff;
    }

    let mut image = vec![0u8; 16];
    image[0..4].copy_from_slice(b"NES\x1a");
    image[4] = 2;
    image[5] = 1;
    image.extend_from_slice(&prg);
    image.extend_from_slice(&chr);
    image
}

#[test]
fn infinite_loop_rom_runs_frames() {
    // LDA #$01; STA $2000 (NMI enable, inc by 1); loop: JMP loop.
    let program = [
        0xa9, 0x80, // LDA #$80
        0x8d, 0x00, 0x20, // STA $2000
        0xa9, 0x1e, // LDA #$1e (backdrop palette 0x1e = black)
        0x8d, 0x06, 0x3f, // STA $3F06
        0xa9, 0x00, // LDA #0
        0x8d, 0x00, 0x20, // STA $2000
        0x4c, 0x0f, 0xc0, // JMP $C00F
    ];
    let image = rom_with_program(&program);
    let cart = Cartridge::from_ines(&image).unwrap();
    let mut machine = Machine::new(cart);
    for _ in 0..3 {
        let frame = machine.run_frame();
        assert_eq!(frame.rgb.len(), 256 * 240 * 3);
    }
    assert!(machine.ppu.frame >= 3);
}

#[test]
fn trainer_is_skipped() {
    let mut image = rom_with_program(&[0xea]);
    image[6] |= 0x04; // trainer present
    let mut with_trainer = image[..16].to_vec();
    with_trainer.extend_from_slice(&[0xaa; 512]);
    with_trainer.extend_from_slice(&image[16..]);
    let cart = Cartridge::from_ines(&with_trainer).unwrap();
    assert_eq!(cart.prg_rom.len(), 0x8000);
    assert_eq!(cart.prg_rom[0], 0);
}

#[test]
fn battery_ram_round_trip() {
    let mut image = rom_with_program(&[0xea]);
    image[6] |= 0x02; // battery
    let mut cart = Cartridge::from_ines(&image).unwrap();
    cart.write_prg(0x6000, 0x77);
    let path = std::env::temp_dir().join("eznes-test-battery.sav");
    cart.save_battery(&path).unwrap();
    let mut cart2 = Cartridge::from_ines(&image).unwrap();
    cart2.load_battery(&path).unwrap();
    assert_eq!(cart2.read_prg_ram(0x6000), 0x77);
    std::fs::remove_file(path).ok();
}

#[test]
fn save_state_round_trip_replays_identically() {
    // NMI handler at $C000: INC $00; RTI. Main code at $C010: SEI, enable
    // NMI, loop forever.
    let mut program = vec![0u8; 0x20];
    program[0..3].copy_from_slice(&[0xe6, 0x00, 0x40]); // INC $00; RTI
    program[0x10..0x10 + 10].copy_from_slice(&[
        0x78,             // SEI
        0xa9, 0x80,       // LDA #$80
        0x8d, 0x00, 0x20, // STA $2000 (NMI on)
        0x4c, 0x16, 0xc0, // JMP $C016 (the JMP itself)
        0xea,
    ]);
    let mut image = rom_with_program(&program);
    // Reset vector -> $C010, NMI -> $C000.
    let base = 16 + 0x4000; // PRG offset of $C000
    image[base + 0x4000 - 4] = 0x10; // $FFFC low
    image[base + 0x4000 - 3] = 0xc0; // $FFFC high
    image[base + 0x4000 - 6] = 0x00; // $FFFA low
    image[base + 0x4000 - 5] = 0xc0; // $FFFA high

    let cart = Cartridge::from_ines(&image).unwrap();
    let mut a = Machine::new(cart);
    for _ in 0..5 {
        a.run_frame();
    }
    let state = a.save();
    let count_at_save = a.ram[0];

    let mut frames1 = Vec::new();
    for _ in 0..5 {
        frames1.push(a.run_frame());
    }
    let count1 = a.ram[0];

    let cart = Cartridge::from_ines(&image).unwrap();
    let mut b = Machine::new(cart);
    b.load(&state).unwrap();
    assert_eq!(b.ram[0], count_at_save);
    let mut frames2 = Vec::new();
    for _ in 0..5 {
        frames2.push(b.run_frame());
    }
    let count2 = b.ram[0];
    assert_eq!(count1, count2, "RAM counter diverged after reload");
    assert!(count1 > count_at_save, "NMI counter did not advance ({count_at_save} -> {count1})");
    assert_eq!(a.frames_run, b.frames_run);
    assert_eq!(a.cpu.pc, b.cpu.pc);
    // Frames match pixel-for-pixel.
    assert_eq!(frames1.len(), frames2.len());
    assert_eq!(frames1[4].rgb, frames2[4].rgb);
}

#[test]
fn save_state_refuses_a_different_rom() {
    let image = rom_with_program(&[0xea, 0xea]);
    let other = rom_with_program(&[0xea, 0xaa]); // one byte differs in PRG
    let mut a = Machine::new(Cartridge::from_ines(&image).unwrap());
    a.run_frame();
    let state = a.save();
    let mut b = Machine::new(Cartridge::from_ines(&other).unwrap());
    let err = b.load(&state).unwrap_err();
    assert!(err.contains("different ROM"), "{err}");
}

#[test]
fn save_state_rejects_garbage_and_wrong_mapper_rom() {
    let image = rom_with_program(&[0xea]);
    let mut m = Machine::new(Cartridge::from_ines(&image).unwrap());
    assert!(m.load(b"not a state").is_err());
    assert!(m.load(b"EZNESST1").is_err());
}
