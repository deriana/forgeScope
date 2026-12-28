//! Stands in for the backend on systems that do not have one yet, so that
//! inspecting files still works there.

use crate::{Architecture, Error, Module, ProcessInfo, Region, Result};

fn unsupported<T>() -> Result<T> {
    Err(Error::Unsupported {
        operation: "inspecting processes".into(),
        reason: format!("there is no backend for {} yet", std::env::consts::OS),
    })
}

pub fn list() -> Result<Vec<ProcessInfo>> {
    unsupported()
}

/// Cannot be created on this system.
#[derive(Debug)]
pub enum Process {}

impl Process {
    pub fn open(_pid: u32) -> Result<Self> {
        unsupported()
    }

    pub fn pid(&self) -> u32 {
        match *self {}
    }

    pub fn architecture(&self) -> Option<Architecture> {
        match *self {}
    }

    pub fn has_exited(&self) -> bool {
        match *self {}
    }

    pub fn regions(&self) -> Result<Vec<Region>> {
        match *self {}
    }

    pub fn read(&self, _address: u64, _len: usize) -> Result<Vec<u8>> {
        match *self {}
    }

    pub fn module_at(&self, _address: u64) -> Option<Module> {
        match *self {}
    }

    pub fn modules(&self) -> Result<Vec<Module>> {
        match *self {}
    }
}
