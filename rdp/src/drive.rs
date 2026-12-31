//! A folder of this computer as a drive on the desktop (device redirection, MS-RDPEFS), through
//! IronRDP's own filesystem backends: they resolve every path below the folder, one part at a
//! time, and follow no links out of it.

use anyhow::Result;
use ironrdp_core::ReadCursor;
use ironrdp_pdu::{PduResult, decode_err, encode_err};
use ironrdp_rdpdr::pdu::{RdpdrPdu, efs, esc};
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
        match req {
            // Windows has a backend that lists every way asked (`listed`).
            R::ServerDriveQueryDirectoryRequest(r) if cfg!(not(windows)) => listed(&mut *self.0, r),
            req => self.0.handle_drive_io_request(req),
        }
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

/// A directory listing from IronRDP's Unix backend, which answers `FileBothDirectoryInformation`
/// alone and says "not supported" to the rest (MS-RDPEFS 2.2.3.3.10): xrdp asks for
/// `FileDirectoryInformation` and Windows for others too, so the drive listed as empty or broken.
/// The backend is asked its one way and each entry put the way the desktop asked.
fn listed(
    backend: &mut dyn RdpdrBackend,
    mut req: efs::ServerDriveQueryDirectoryRequest,
) -> PduResult<Vec<SvcMessage>> {
    use efs::FileInformationClassLevel as Class;
    let asked = req.file_info_class_lvl.clone();
    req.file_info_class_lvl = Class::FILE_BOTH_DIRECTORY_INFORMATION;
    let answers = backend.handle_drive_io_request(efs::ServerDriveIoRequest::ServerDriveQueryDirectoryRequest(req))?;
    if asked == Class::FILE_BOTH_DIRECTORY_INFORMATION {
        return Ok(answers);
    }
    answers.into_iter().map(|a| recast(a, &asked)).collect()
}

/// The backend's answer, already made up as a message, taken apart and built in the class `asked`.
fn recast(answer: SvcMessage, asked: &efs::FileInformationClassLevel) -> PduResult<SvcMessage> {
    use efs::{FileInformationClass as Info, FileInformationClassLevel as Class};
    let bytes = answer.encode_unframed_pdu().map_err(|e| encode_err!(e))?;
    // Past the RDPDR header (component and packet id).
    let mut src = ReadCursor::new(bytes.get(4..).unwrap_or_default());
    let reply = efs::DeviceIoResponse::decode(&mut src).map_err(|e| decode_err!(e))?;
    let mut answer = efs::ClientDriveQueryDirectoryResponse::decode_for_class(
        Class::FILE_BOTH_DIRECTORY_INFORMATION,
        reply,
        &mut src,
    )
    .map_err(|e| decode_err!(e))?;
    answer.buffer = answer.buffer.map(|b| {
        let Info::BothDirectory(f) = b else { return b };
        let (made, read, written, changed, size, attributes, name) = (
            f.creation_time,
            f.last_access_time,
            f.last_write_time,
            f.change_time,
            f.end_of_file,
            f.file_attributes,
            f.file_name,
        );
        match *asked {
            Class::FILE_DIRECTORY_INFORMATION => Info::Directory(efs::FileDirectoryInformation::new(
                made, read, written, changed, size, attributes, name,
            )),
            Class::FILE_FULL_DIRECTORY_INFORMATION => Info::FullDirectory(efs::FileFullDirectoryInformation::new(
                made, read, written, changed, size, attributes, name,
            )),
            // The decoder lets no other class through.
            _ => Info::Names(efs::FileNamesInformation::new(name)),
        }
    });
    Ok(SvcMessage::from(RdpdrPdu::ClientDriveQueryDirectoryResponse(answer)))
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
    use super::*;

    /// Answers a listing as IronRDP's Unix backend does: one class only.
    #[derive(Debug)]
    struct OneClass;
    ironrdp_core::impl_as_any!(OneClass);
    impl RdpdrBackend for OneClass {
        fn handle_server_device_announce_response(&mut self, _: efs::ServerDeviceAnnounceResponse) -> PduResult<()> {
            Ok(())
        }
        fn handle_scard_call(
            &mut self,
            _: efs::DeviceControlRequest<esc::ScardIoCtlCode>,
            _: esc::ScardCall,
        ) -> PduResult<Vec<SvcMessage>> {
            Ok(vec![])
        }
        fn handle_drive_io_request(&mut self, req: efs::ServerDriveIoRequest) -> PduResult<Vec<SvcMessage>> {
            let efs::ServerDriveIoRequest::ServerDriveQueryDirectoryRequest(r) = req else { return Ok(vec![]) };
            let both = r.file_info_class_lvl == efs::FileInformationClassLevel::FILE_BOTH_DIRECTORY_INFORMATION;
            let buffer = both.then(|| {
                let attributes = efs::FileAttributes::FILE_ATTRIBUTE_ARCHIVE;
                efs::FileInformationClass::BothDirectory(efs::FileBothDirectoryInformation::new(
                    1,
                    2,
                    3,
                    4,
                    5,
                    attributes,
                    "a.txt".into(),
                ))
            });
            let status = if both { efs::NtStatus::SUCCESS } else { efs::NtStatus::NOT_SUPPORTED };
            let response = efs::ClientDriveQueryDirectoryResponse {
                device_io_reply: efs::DeviceIoResponse::new(r.device_io_request, status),
                buffer,
            };
            Ok(vec![SvcMessage::from(RdpdrPdu::ClientDriveQueryDirectoryResponse(response))])
        }
    }

    #[test]
    fn a_listing_is_answered_the_way_it_was_asked() {
        use efs::{FileInformationClass as Info, FileInformationClassLevel as Class};
        for class in [
            Class::FILE_DIRECTORY_INFORMATION,
            Class::FILE_FULL_DIRECTORY_INFORMATION,
            Class::FILE_BOTH_DIRECTORY_INFORMATION,
            Class::FILE_NAMES_INFORMATION,
        ] {
            let request = efs::ServerDriveQueryDirectoryRequest {
                device_io_request: efs::DeviceIoRequest {
                    device_id: 1,
                    file_id: 2,
                    completion_id: 3,
                    major_function: efs::MajorFunction::DirectoryControl,
                    minor_function: efs::MinorFunction::IRP_MN_QUERY_DIRECTORY,
                },
                file_info_class_lvl: class.clone(),
                initial_query: 1,
                path: "\\*".into(),
            };
            let bytes = listed(&mut OneClass, request).unwrap()[0].encode_unframed_pdu().unwrap();
            let mut src = ReadCursor::new(&bytes[4..]);
            let reply = efs::DeviceIoResponse::decode(&mut src).unwrap();
            assert_eq!((reply.completion_id, reply.io_status), (3, efs::NtStatus::SUCCESS));
            let info = efs::ClientDriveQueryDirectoryResponse::decode_for_class(class.clone(), reply, &mut src)
                .unwrap()
                .buffer
                .unwrap();
            let (name, size) = match info {
                Info::Directory(f) => (f.file_name, f.end_of_file),
                Info::FullDirectory(f) => (f.file_name, f.end_of_file),
                Info::BothDirectory(f) => (f.file_name, f.end_of_file),
                Info::Names(f) => (f.file_name, 5),
                other => panic!("{other:?}"),
            };
            assert_eq!((name.as_str(), size), ("a.txt", 5));
            assert!(src.is_empty());
        }
    }

    #[test]
    fn xrdp_paths_get_backslashes() {
        let mut path = "/sub/notes.txt".to_string();
        super::backslashed(&mut path);
        assert_eq!(path, "\\sub\\notes.txt");
    }
}
