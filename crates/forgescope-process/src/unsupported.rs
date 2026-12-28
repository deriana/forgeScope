//! Stands in for the backend on systems that do not have one yet, so that
//! inspecting files still works there.

use std::time::Duration;

use crate::{Architecture, Error, FileList, Module, ProcessInfo, Region, Result, Socket, Usage};

fn unsupported<T>() -> Result<T> {
    Err(Error::Unsupported {
        operation: "inspecting processes".into(),
        reason: format!("there is no backend for {} yet", std::env::consts::OS),
    })
}

pub fn list() -> Result<Vec<ProcessInfo>> {
    unsupported()
}

pub fn sockets() -> Result<Vec<Socket>> {
    unsupported()
}

pub fn cpu_count() -> u32 {
    1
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

    pub fn exit_code(&self) -> Option<u32> {
        match *self {}
    }

    pub fn cpu_time(&self) -> Result<Duration> {
        match *self {}
    }

    pub fn usage(&self) -> Result<Usage> {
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

    pub fn module(&self, _base: u64) -> Option<Module> {
        match *self {}
    }

    pub fn module_bases(&self) -> Result<Vec<u64>> {
        match *self {}
    }

    pub fn modules(&self) -> Result<Vec<Module>> {
        match *self {}
    }
}

/// Cannot be created on this system.
#[derive(Debug)]
pub enum Files {}

impl Files {
    pub fn new(process: &Process) -> Result<Self> {
        match *process {}
    }

    pub fn list(&mut self) -> Result<FileList> {
        match *self {}
    }
}
