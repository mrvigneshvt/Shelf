use bytemuck::{Pod, cast_slice};
use rustix::mm::{Advice, MapFlags, ProtFlags, madvise, mmap, mmap_anonymous, munmap};
use std::{
    ffi::c_void,
    fs::File,
    io::{self, Error},
    marker::PhantomData,
    ops::{Deref, Range},
    path::PathBuf,
    ptr::null_mut,
    sync::Arc,
};

const PAGE: usize = 4096;

pub struct Mapping {
    start: *mut c_void,
    length: usize,
}

unsafe impl Send for Mapping {}
unsafe impl Sync for Mapping {}

impl Mapping {
    /// Maps the parts of a file behind each other, so that they read like the whole file.
    /// Parts are never changed in place: a new file has a new name.
    pub fn open(parts: &[PathBuf]) -> io::Result<Mapping> {
        let files: Vec<File> = parts.iter().map(File::open).collect::<Result<_, _>>()?;
        let sizes = files.iter().map(|file| Ok(file.metadata()?.len() as usize));
        let sizes: Vec<usize> = sizes.collect::<io::Result<_>>()?;
        let (_, inner) = sizes.split_last().ok_or(Error::other("no parts"))?;
        if sizes.contains(&0) || inner.iter().any(|size| size % PAGE != 0) {
            return Err(Error::other("parts of a wrong size"));
        }

        let length = sizes.iter().sum();
        let reserved = MapFlags::PRIVATE | MapFlags::NORESERVE;
        let start =
            unsafe { mmap_anonymous(null_mut(), length, ProtFlags::empty(), reserved) }?;
        let mapping = Mapping { start, length };

        let mut offset = 0;
        for (file, size) in files.iter().zip(sizes) {
            let flags = MapFlags::SHARED | MapFlags::FIXED;
            unsafe {
                mmap(start.byte_add(offset), size, ProtFlags::READ, flags, file, 0)
            }?;
            offset += size;
        }
        unsafe { madvise(start, length, Advice::WillNeed) }?;
        Ok(mapping)
    }
}

impl Deref for Mapping {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.start.cast(), self.length) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        let _ = unsafe { munmap(self.start, self.length) };
    }
}

pub struct Column<T> {
    mapping: Arc<Mapping>,
    range: Range<usize>,
    kind: PhantomData<T>,
}

impl<T: Pod> Column<T> {
    pub fn new(mapping: Arc<Mapping>, range: Range<usize>) -> Option<Column<T>> {
        bytemuck::try_cast_slice::<u8, T>(mapping.get(range.clone())?).ok()?;
        Some(Column { mapping, range, kind: PhantomData })
    }
}

impl<T: Pod> Deref for Column<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        cast_slice(&self.mapping[self.range.clone()])
    }
}
