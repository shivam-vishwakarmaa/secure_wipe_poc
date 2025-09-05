fn main() {
    println!("Hello, world!");
}
use clap::Parser;
use dialoguer::{theme::ColorfulTheme, Confirm};
use indicatif::{ProgressBar, ProgressStyle};
use lsblk::{BlockDevice, MountPoint};
use nix::unistd::fsync;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::process;

/// A Proof of Concept for a Secure Data Wiping Tool
#
#[command(author, version, about, long_about = None)]
struct Args {
    /// List all available block devices
    #[arg(short, long)]
    list: bool,

    /// The device to wipe (e.g., /dev/sdb)
    #[arg(short, long)]
    device: Option<String>,
}

fn main() {
    let args = Args::parse();

    if args.list {
        list_devices();
    } else if let Some(device_path) = args.device {
        // Ensure the user is running with root privileges
        if!nix::unistd::Uid::current().is_root() {
            eprintln!("Error: This operation requires root privileges. Please run with sudo.");
            process::exit(1);
        }
        wipe_device(&device_path);
    } else {
        println!("No action specified. Use --list to see devices or --device to specify a device to wipe.");
        println!("For more options, run with --help.");
    }
}

/// Lists all non-loopback block devices found on the system.
fn list_devices() {
    println!("{:<12} {:<12} {:<10} {:<40} {}", "NAME", "SIZE", "TYPE", "MODEL", "MOUNTPOINT");
    println!("{:-<12} {:-<12} {:-<10} {:-<40} {:-<20}}", "", "", "", "", "");

    let devices = BlockDevice::list().expect("Failed to list block devices");
    for device in devices {
        // Filter out loop devices for clarity
        if device.maj == 7 {
            continue;
        }

        let size = device.size.unwrap_or(0);
        let size_gb = size as f64 / 1_073_741_824.0; // Bytes to GiB
        let mount_point = get_mountpoint_string(&device.mountpoints);

        println!(
            "{:<12} {:<12.2} {:<10} {:<40} {}",
            format!("/dev/{}", device.name),
            format!("{:.2} GiB", size_gb),
            device.device_type.as_deref().unwrap_or("N/A"),
            device.model.as_deref().unwrap_or("N/A"),
            mount_point
        );
    }
}

/// Gets a formatted string of mount points.
fn get_mountpoint_string(mounts: &[MountPoint]) -> String {
    if mounts.is_empty() {
        "Not mounted".to_string()
    } else {
        mounts
           .iter()
           .map(|mp| mp.mountpoint.to_string_lossy().to_string())
           .collect::<Vec<String>>()
           .join(", ")
    }
}

/// Performs a one-pass zero overwrite on the specified device.
fn wipe_device(device_path_str: &str) {
    let device_path = Path::new(device_path_str);

    // --- Safety Checks ---
    if!device_path.exists() {
        eprintln!("Error: Device '{}' not found.", device_path_str);
        process::exit(1);
    }

    let devices = BlockDevice::list().expect("Failed to list block devices");
    let device_info = devices.iter().find(|d| Path::new("/dev/").join(&d.name) == device_path);

    let (model, size_bytes) = match device_info {
        Some(dev) => (
            dev.model.as_deref().unwrap_or("Unknown Model").to_string(),
            dev.size.unwrap_or(0),
        ),
        None => {
            eprintln!("Error: Could not get information for device '{}'. Is it a block device?", device_path_str);
            process::exit(1);
        }
    };

    if size_bytes == 0 {
        eprintln!("Error: Cannot determine size of device '{}'.", device_path_str);
        process::exit(1);
    }

    // --- User Confirmation ---
    println!("\n!!! WARNING: POTENTIAL DATA DESTRUCTION!!!");
    println!("You are about to securely wipe the following device:");
    println!("  Device: {}", device_path_str);
    println!("  Model:  {}", model);
    println!("  Size:   {:.2} GiB", size_bytes as f64 / 1_073_741_824.0);
    println!("\nThis operation is IRREVERSIBLE. All data on this device will be permanently destroyed.");

    if!Confirm::with_theme(&ColorfulTheme::default())
       .with_prompt("Are you absolutely sure you want to continue?")
       .default(false)
       .interact()
       .unwrap_or(false)
    {
        println!("Operation cancelled.");
        process::exit(0);
    }
    
    if!Confirm::with_theme(&ColorfulTheme::default())
       .with_prompt("Final confirmation. Proceed with wipe?")
       .default(false)
       .interact()
       .unwrap_or(false)
    {
        println!("Operation cancelled.");
        process::exit(0);
    }

    // --- Wiping Logic ---
    println!("\nStarting wipe operation on {}...", device_path_str);

    let file = match OpenOptions::new().write(true).open(device_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Error: Failed to open device '{}' for writing: {}", device_path_str, e);
            process::exit(1);
        }
    };

    let file_size = file.metadata().unwrap().len();
    let mut writer = BufWriter::with_capacity(1_048_576, file); // 1MB buffer

    let pb = ProgressBar::new(file_size);
    pb.set_style(ProgressStyle::default_bar()
       .template("{spinner:.green} [{elapsed_precise}][{bar:40.cyan/blue}] {bytes}/{total_bytes} ({eta})")
       .unwrap()
       .progress_chars("#>-"));

    let buffer = vec![0u8; 1_048_576]; // 1MB chunk of zeros
    let mut written_bytes = 0;

    while written_bytes < file_size {
        let bytes_to_write = buffer.len().min((file_size - written_bytes) as usize);
        if let Err(e) = writer.write_all(&buffer[..bytes_to_write]) {
            eprintln!("\nError during write operation: {}", e);
            process::exit(1);
        }
        written_bytes += bytes_to_write as u64;
        pb.set_position(written_bytes);
    }

    // Ensure all data is written to the physical device
    if let Err(e) = writer.flush() {
        eprintln!("\nError flushing buffer: {}", e);
    }
    
    let fd = writer.get_ref().as_raw_fd();
    if let Err(e) = fsync(fd) {
        eprintln!("\nError calling fsync: {}. Data may not be fully written.", e);
    }

    pb.finish_with_message("Wipe complete.");
    println!("\nSuccessfully wiped device {}.", device_path_str);
}