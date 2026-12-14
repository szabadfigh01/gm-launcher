#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod content;
mod runner;
mod ui;
mod update;

use std::path::PathBuf;

/// A tartalom gyökere: az a mappa, amelyben a `PowerShell_Scripts` van.
/// `--root <mappa>` felülírja; különben az exe mappájától felfelé keresünk.
fn find_root() -> PathBuf {
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        if a == "--root" {
            if let Some(p) = args.next() {
                return PathBuf::from(p);
            }
        }
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    for dir in exe_dir.ancestors() {
        for candidate in [dir.to_path_buf(), dir.join("geomsoft")] {
            if candidate.join("PowerShell_Scripts").is_dir() {
                return candidate;
            }
        }
    }
    exe_dir
}

/// OpenGL, ha van hozzá illesztőprogram, különben DirectX 12.
///
/// Az OpenGL azért az első, mert mérés szerint az AMD DirectX 12 illesztőprogramja tétlenül is
/// lefoglal egy teljes processzormagot. Illesztőprogram nélkül viszont csak a DX12 (WARP) működik.
/// A `WGPU_BACKEND` környezeti változó mindkettőt felülírja.
fn pick_backend() -> eframe::wgpu::Backends {
    use eframe::wgpu;

    if let Some(backends) = wgpu::Backends::from_env() {
        return backends;
    }
    let has_opengl = std::panic::catch_unwind(|| {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::GL,
            ..Default::default()
        });
        !instance.enumerate_adapters(wgpu::Backends::GL).is_empty()
    })
    .unwrap_or(false);
    if has_opengl { wgpu::Backends::GL } else { wgpu::Backends::DX12 }
}

fn graphics() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::{egui_wgpu, wgpu};

    let mut setup = egui_wgpu::WgpuSetupCreateNew::default();
    setup.instance_descriptor.backends = pick_backend();
    setup.power_preference = wgpu::PowerPreference::LowPower;
    let default_device = setup.device_descriptor.clone();
    setup.device_descriptor = std::sync::Arc::new(move |adapter| wgpu::DeviceDescriptor {
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        ..default_device(adapter)
    });
    egui_wgpu::WgpuConfiguration { wgpu_setup: setup.into(), ..Default::default() }
}

fn main() -> eframe::Result {
    let root = find_root();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([900.0, 600.0])
            .with_title("Geomega Launcher"),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: graphics(),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Geomega Launcher",
        options,
        Box::new(move |cc| Ok(Box::new(ui::App::new(cc, root)))),
    )
}
