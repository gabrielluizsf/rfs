use rfs_br::file_system::LocalFileSystem;
use std::io::Read;

#[test]
fn reads_pieces_of_a_file() {
    let path = std::env::temp_dir().join(format!("rfs-chunks-{}", std::process::id()));
    let data: Vec<u8> = (0..100_000u32).flat_map(u32::to_le_bytes).collect();
    std::fs::write(&path, &data).unwrap();
    let fs = LocalFileSystem::new();

    assert_eq!(fs.read_range(&path, 0, 0).unwrap(), b"");
    assert_eq!(fs.read_range(&path, 7, 50).unwrap(), &data[7..57]);
    let size = data.len() as u64;
    assert_eq!(
        fs.read_range(&path, size - 3, 50).unwrap(),
        &data[data.len() - 3..]
    );
    assert_eq!(fs.read_range(&path, size + 10, 50).unwrap(), b"");
    // a huge length only reads what exists
    assert_eq!(fs.read_range(&path, 0, u64::MAX).unwrap(), data);

    let pieces: Vec<u8> = (0..size)
        .step_by(4096)
        .flat_map(|at| fs.read_range(&path, at, 4096).unwrap())
        .collect();
    assert_eq!(pieces, data);

    let mut rest = Vec::new();
    fs.open_at(&path, 1000)
        .unwrap()
        .read_to_end(&mut rest)
        .unwrap();
    assert_eq!(rest, &data[1000..]);

    std::fs::remove_file(&path).unwrap();
    assert!(fs.read_range(&path, 0, 1).is_err());
}
