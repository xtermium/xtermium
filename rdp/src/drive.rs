//! A folder of this computer as a drive on the desktop (device redirection, MS-RDPEFS), through
//! IronRDP's own filesystem backends: they resolve every path below the folder, one part at a
//! time, and follow no links out of it.

use anyhow::Result;
use ironrdp_pdu::PduResult;
use ironrdp_rdpdr::pdu::{efs, esc};
use ironrdp_rdpdr::{Rdpdr, RdpdrBackend};
use ironrdp_session::ActiveStage;
use ironrdp_svc::{SvcMessage, SvcProcessorMessages};

/// What the drive is called on the desktop ("xtermium on <this computer>").
const NAME: &str = "xtermium";
/// The one device there is.
const ID: u32 = 1;

/// The channel sharing `folder`; None for no folder, an error for one that can't be shared (it
/// isn't there, or isn't a folder on a local drive).
pub fn channel(folder: &str) -> Result<Option<Rdpdr>> {
    if folder.trim().is_empty() {
        return Ok(None);
    }
    anyhow::ensure!(std::path::Path::new(folder).is_dir(), "{folder} isn't a folder");
    let computer = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "xtermium".into());
    #[cfg(windows)]
    let backend = {
        use ironrdp_rdpdr_native::{RedirectedDrive, WindowsRdpdrBackendFactory};
        let drive = RedirectedDrive::new(ID, NAME, folder, false).map_err(|e| anyhow::anyhow!("{folder}: {e}"))?;
        Box::new(WindowsRdpdrBackendFactory::new(drive).build()) as Box<dyn RdpdrBackend>
    };
    #[cfg(not(windows))]
    let backend = Box::new(ironrdp_rdpdr_native::backend::NixRdpdrBackend::new(folder.to_string())) as Box<dyn RdpdrBackend>;
    Ok(Some(Rdpdr::new(Box::new(Slashes(backend)), computer).with_drives(Some(vec![(ID, NAME.to_string())]))))
}

/// The backend, given every path with backslashes. Windows sends them so; xrdp names a file it
/// opens, creates or renames with forward slashes ("/notes.txt"), which IronRDP's backends turn
/// away, so nothing on the drive could be read or written from an xrdp desktop.
///
/// Every method of the trait is passed on by name: one left to its default would quietly drop
/// what the backend does there. When ironrdp-rdpdr grows a method, it is added here.
#[derive(Debug)]
struct Slashes(Box<dyn RdpdrBackend>);
ironrdp_core::impl_as_any!(Slashes);

fn backslashed(path: &mut String) {
    if path.contains('/') {
        *path = path.replace('/', "\\");
    }
}

impl RdpdrBackend for Slashes {
    fn max_filesystem_message_size(&self) -> Option<usize> {
        self.0.max_filesystem_message_size()
    }
    fn supports_drive_security(&self) -> bool {
        self.0.supports_drive_security()
    }
    fn reset(&mut self) -> PduResult<()> {
        self.0.reset()
    }
    fn restore_drive(&mut self, device_id: u32) -> PduResult<()> {
        self.0.restore_drive(device_id)
    }
    fn add_drive(&mut self, device_id: u32) -> PduResult<()> {
        self.0.add_drive(device_id)
    }
    fn remove_drive(&mut self, device_id: u32) -> PduResult<Vec<SvcMessage>> {
        self.0.remove_drive(device_id)
    }
    fn handle_server_device_announce_response(&mut self, pdu: efs::ServerDeviceAnnounceResponse) -> PduResult<()> {
        self.0.handle_server_device_announce_response(pdu)
    }
    fn handle_scard_call(&mut self, req: efs::DeviceControlRequest<esc::ScardIoCtlCode>, call: esc::ScardCall) -> PduResult<Vec<SvcMessage>> {
        self.0.handle_scard_call(req, call)
    }
    fn handle_drive_io_request(&mut self, mut req: efs::ServerDriveIoRequest) -> PduResult<Vec<SvcMessage>> {
        use efs::{FileInformationClass, ServerDriveIoRequest as R};
        match &mut req {
            R::ServerCreateDriveRequest(r) => backslashed(&mut r.path),
            R::ServerDriveQueryDirectoryRequest(r) => backslashed(&mut r.path),
            R::ServerDriveSetInformationRequest(r) => {
                if let FileInformationClass::Rename(to) = &mut r.set_buffer {
                    backslashed(&mut to.file_name);
                }
            }
            _ => {}
        }
        self.0.handle_drive_io_request(req)
    }
    fn handle_drive_device_control(&mut self, req: efs::DecodedDeviceControlRequest<efs::AnyIoCtlCode>) -> PduResult<Vec<SvcMessage>> {
        self.0.handle_drive_device_control(req)
    }
    fn poll_deferred_messages(&mut self) -> PduResult<Vec<SvcMessage>> {
        self.0.poll_deferred_messages()
    }
    fn handle_user_logged_on(&mut self, rdpdr: &mut Rdpdr) -> PduResult<Vec<SvcMessage>> {
        self.0.handle_user_logged_on(rdpdr)
    }
    fn handle_printer_io_request(&mut self, req: efs::PrinterIoRequest) -> PduResult<Vec<SvcMessage>> {
        self.0.handle_printer_io_request(req)
    }
    fn handle_port_io_request(&mut self, req: ironrdp_rdpdr::pdu::esp::PortIoRequest) -> PduResult<Vec<SvcMessage>> {
        self.0.handle_port_io_request(req)
    }
    fn handle_printer_using_xps(&mut self, device_id: u32) -> PduResult<()> {
        self.0.handle_printer_using_xps(device_id)
    }
    fn prints_xps(&self) -> bool {
        self.0.prints_xps()
    }
    fn reject_printer_write(&mut self, req: efs::DeviceIoRequest) -> PduResult<Vec<SvcMessage>> {
        self.0.reject_printer_write(req)
    }
}

/// What the drive finished since the last look (a watched folder changed, a lock was let go):
/// frames for the connection. Reads and writes answer as they come; only what waits ends up here.
/// ponytail: looked at once a second with the clipboard's tick, so a folder watched on the
/// desktop shows a change up to a second late; the backend has no way to wake us.
pub fn tick(stage: &mut ActiveStage) -> Vec<Vec<u8>> {
    let Some(drive) = stage.get_svc_processor_mut::<Rdpdr>() else { return vec![] };
    let Ok(messages) = drive.poll_deferred_messages() else { return vec![] };
    if messages.is_empty() {
        return vec![];
    }
    stage.process_svc_processor_messages(SvcProcessorMessages::<Rdpdr>::new(messages)).ok().into_iter().collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn xrdp_paths_get_backslashes() {
        let mut path = "/sub/notes.txt".to_string();
        super::backslashed(&mut path);
        assert_eq!(path, "\\sub\\notes.txt");
    }
}
