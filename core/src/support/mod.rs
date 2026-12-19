//! 公共小件：原子写文件等。

pub mod atomic_file;
pub mod fs_error;
pub mod version;

pub use atomic_file::atomic_write_file;
