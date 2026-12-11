//! Contacts.framework through objc2

use crate::{display_name, Access, SystemContact};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject};
use objc2::AnyThread;
use objc2_contacts::{
    CNAuthorizationStatus, CNContact, CNContactEmailAddressesKey, CNContactFamilyNameKey, CNContactFetchRequest,
    CNContactGivenNameKey, CNContactNicknameKey, CNContactOrganizationNameKey, CNContactStore, CNEntityType,
    CNKeyDescriptor,
};
use objc2_foundation::{NSArray, NSBundle, NSCopying, NSError, NSString};
use std::cell::RefCell;
use std::ptr::NonNull;
use std::sync::Mutex;

/// A process whose bundle has no NSContactsUsageDescription is killed by
/// the system the moment it touches Contacts (`cargo run`, outside the app
/// bundle), so such a build never asks
fn has_usage_description() -> bool {
    let bundle = NSBundle::mainBundle();
    let key = NSString::from_str("NSContactsUsageDescription");
    bundle.objectForInfoDictionaryKey(&key).is_some()
}

pub fn access() -> Access {
    if !has_usage_description() {
        return Access::Unavailable;
    }
    let status = unsafe { CNContactStore::authorizationStatusForEntityType(CNEntityType::Contacts) };
    match status {
        CNAuthorizationStatus::NotDetermined => Access::NotDetermined,
        CNAuthorizationStatus::Authorized | CNAuthorizationStatus::Limited => Access::Granted,
        _ => Access::Denied,
    }
}

pub fn request_access(done: impl FnOnce(bool) + Send + 'static) {
    if access() != Access::NotDetermined {
        done(access() == Access::Granted);
        return;
    }
    let done = Mutex::new(Some(done));
    let block = RcBlock::new(move |granted: Bool, _err: *mut NSError| {
        if let Some(f) = done.lock().unwrap_or_else(|e| e.into_inner()).take() {
            f(granted.as_bool());
        }
    });
    let store = unsafe { CNContactStore::new() };
    unsafe { store.requestAccessForEntityType_completionHandler(CNEntityType::Contacts, &block) };
}

fn key(k: &'static NSString) -> Retained<ProtocolObject<dyn CNKeyDescriptor>> {
    ProtocolObject::from_retained(k.copy())
}

pub fn load() -> Result<Vec<SystemContact>, String> {
    let keys: Retained<NSArray<ProtocolObject<dyn CNKeyDescriptor>>> = unsafe {
        NSArray::from_retained_slice(&[
            key(CNContactGivenNameKey),
            key(CNContactFamilyNameKey),
            key(CNContactNicknameKey),
            key(CNContactOrganizationNameKey),
            key(CNContactEmailAddressesKey),
        ])
    };
    let request = unsafe { CNContactFetchRequest::initWithKeysToFetch(CNContactFetchRequest::alloc(), &keys) };
    let store = unsafe { CNContactStore::new() };
    let out: RefCell<Vec<SystemContact>> = RefCell::new(Vec::new());
    let block = block2::StackBlock::new(|contact: NonNull<CNContact>, _stop: NonNull<Bool>| {
        let contact = unsafe { contact.as_ref() };
        let emails: Vec<String> = unsafe { contact.emailAddresses() }
            .iter()
            .map(|labeled| unsafe { labeled.value() }.to_string())
            .filter(|e| e.contains('@'))
            .collect();
        if emails.is_empty() {
            return;
        }
        let name = unsafe {
            display_name(
                &contact.givenName().to_string(),
                &contact.familyName().to_string(),
                &contact.nickname().to_string(),
                &contact.organizationName().to_string(),
            )
        };
        out.borrow_mut().push(SystemContact { name, emails });
    });
    let mut error: Option<Retained<NSError>> = None;
    let ok = unsafe { store.enumerateContactsWithFetchRequest_error_usingBlock(&request, Some(&mut error), &block) };
    if !ok {
        return Err(error.map(|e| e.localizedDescription().to_string()).unwrap_or_else(|| "unknown error".into()));
    }
    Ok(out.into_inner())
}
