use std::ffi::{CStr, c_int, c_long, c_uint, c_ulong, c_void};

use crate::cxx::{Returned, SharedPtr, Str, Unused, Vector};

type Ptr = *mut c_void;
type StrRef<'a> = *const Str<'a>;
type SharedRef = *const SharedPtr;
pub type DialogHandler = unsafe extern "C" fn(i64, *mut SharedPtr, *mut SharedPtr);
pub type CredentialsHandler = unsafe extern "C" fn(*mut SharedPtr, *mut SharedPtr);

macro_rules! bindings {
    ($($(#[$doc:meta])* $name:ident = $symbol:literal : fn($($arg:tt)*) -> $ret:ty;)*) => {

        pub struct Api {
            $($(#[$doc])* pub $name: unsafe extern "C" fn($($arg)*) -> $ret,)*
            pub config_vtable: *const c_void,
            pub dialog_response_vtable: *const c_void,
            pub credentials_response_vtable: *const c_void,
            pub http_message_vtable: *const c_void,
        }


        unsafe impl Sync for Api {}

        impl Api {


            pub unsafe fn resolve(library: &super::loader::Android) -> Result<Api, String> {
                let symbol = |name: &str| {
                    let name = CStr::from_bytes_with_nul(name.as_bytes())
                        .expect("symbol names carry their own NUL");

                    unsafe { library.symbol(name) }
                };
                Ok(Api {
                    $(
                        $name: {
                            let address = symbol(concat!($symbol, "\0"))?;

                            unsafe {
                                std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg)*) -> $ret>(
                                    address,
                                )
                            }
                        },
                    )*
                    config_vtable: symbol(config_vtable())?,
                    dialog_response_vtable: symbol(dialog_response_vtable())?,
                    credentials_response_vtable: symbol(credentials_response_vtable())?,
                    http_message_vtable: symbol(http_message_vtable())?,
                })
            }
        }
    };
}

fn config_vtable() -> &'static str {
    "_ZTVNSt6__ndk120__shared_ptr_emplaceIN17storeservicescore20RequestContextConfigENS_9allocatorIS2_EEEE\0"
}

fn dialog_response_vtable() -> &'static str {
    "_ZTVNSt6__ndk120__shared_ptr_emplaceIN17storeservicescore22ProtocolDialogResponseENS_9allocatorIS2_EEEE\0"
}

fn credentials_response_vtable() -> &'static str {
    "_ZTVNSt6__ndk120__shared_ptr_emplaceIN17storeservicescore19CredentialsResponseENS_9allocatorIS2_EEEE\0"
}

fn http_message_vtable() -> &'static str {
    "_ZTVNSt6__ndk120__shared_ptr_emplaceIN13mediaplatform11HTTPMessageENS_9allocatorIS2_EEEE\0"
}

bindings! {
    foothill_configure = "_ZN14FootHillConfig6configERKNSt6__ndk112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE": fn(StrRef<'_>) -> ();
    device_guid_shared = "_ZN17storeservicescore10DeviceGUID8instanceEv": fn() -> Returned<SharedPtr>;
    device_guid_setup = "_ZN17storeservicescore10DeviceGUID9configureERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEES9_RKjRKb": fn(Ptr, StrRef<'_>, StrRef<'_>, *const c_uint, *const u8) -> Unused;
    device_guid_value = "_ZN17storeservicescore10DeviceGUID4guidEv": fn(Ptr) -> Returned<SharedPtr>;
    data_bytes = "_ZNK13mediaplatform4Data5bytesEv": fn(Ptr) -> Ptr;
    data_len = "_ZNK13mediaplatform4Data6lengthEv": fn(Ptr) -> usize;

    context_shared = "_ZNSt6__ndk110shared_ptrIN17storeservicescore14RequestContextEE11make_sharedIJRNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEEEEES3_DpOT_": fn(StrRef<'_>) -> Returned<SharedPtr>;
    config_new = "_ZN17storeservicescore20RequestContextConfigC2Ev": fn(Ptr) -> ();
    config_base_dir = "_ZN17storeservicescore20RequestContextConfig20setBaseDirectoryPathERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    config_client = "_ZN17storeservicescore20RequestContextConfig19setClientIdentifierERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    config_version = "_ZN17storeservicescore20RequestContextConfig20setVersionIdentifierERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    config_platform = "_ZN17storeservicescore20RequestContextConfig21setPlatformIdentifierERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    config_product = "_ZN17storeservicescore20RequestContextConfig17setProductVersionERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    config_model = "_ZN17storeservicescore20RequestContextConfig14setDeviceModelERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    config_build = "_ZN17storeservicescore20RequestContextConfig15setBuildVersionERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    config_locale = "_ZN17storeservicescore20RequestContextConfig19setLocaleIdentifierERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    config_language = "_ZN17storeservicescore20RequestContextConfig21setLanguageIdentifierERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    context_configure = "_ZN21RequestContextManager9configureERKNSt6__ndk110shared_ptrIN17storeservicescore14RequestContextEEE": fn(SharedRef) -> ();
    context_init = "_ZN17storeservicescore14RequestContext4initERKNSt6__ndk110shared_ptrINS_20RequestContextConfigEEE": fn(Ptr, SharedRef) -> Unused;
    context_fairplay_dir = "_ZN17storeservicescore14RequestContext24setFairPlayDirectoryPathERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    context_storefront = "_ZNK17storeservicescore14RequestContext20storeFrontIdentifierERKNSt6__ndk110shared_ptrINS_6URLBagEEE": fn(Ptr, SharedRef) -> Returned<Str<'static>>;
    context_fairplay = "_ZN17storeservicescore14RequestContext8fairPlayEv": fn(Ptr) -> Returned<SharedPtr>;
    subscription_status = "_ZN17storeservicescore8FairPlay21getSubscriptionStatusEv": fn(Ptr) -> Vector;

    presentation_shared = "_ZNSt6__ndk110shared_ptrIN20androidstoreservices28AndroidPresentationInterfaceEE11make_sharedIJEEES3_DpOT_": fn() -> Returned<SharedPtr>;
    presentation_dialog = "_ZN20androidstoreservices28AndroidPresentationInterface16setDialogHandlerEPFvlNSt6__ndk110shared_ptrIN17storeservicescore14ProtocolDialogEEENS2_INS_36AndroidProtocolDialogResponseHandlerEEEE": fn(Ptr, DialogHandler) -> ();
    presentation_credentials = "_ZN20androidstoreservices28AndroidPresentationInterface21setCredentialsHandlerEPFvNSt6__ndk110shared_ptrIN17storeservicescore18CredentialsRequestEEENS2_INS_33AndroidCredentialsResponseHandlerEEEE": fn(Ptr, CredentialsHandler) -> ();
    context_presentation = "_ZN17storeservicescore14RequestContext24setPresentationInterfaceERKNSt6__ndk110shared_ptrINS_21PresentationInterfaceEEE": fn(Ptr, SharedRef) -> ();
    dialog_title = "_ZNK17storeservicescore14ProtocolDialog5titleEv": fn(Ptr) -> Ptr;
    dialog_message = "_ZNK17storeservicescore14ProtocolDialog7messageEv": fn(Ptr) -> Ptr;
    dialog_buttons = "_ZNK17storeservicescore14ProtocolDialog7buttonsEv": fn(Ptr) -> Ptr;
    button_title = "_ZNK17storeservicescore14ProtocolButton5titleEv": fn(Ptr) -> Ptr;
    dialog_response_new = "_ZN17storeservicescore22ProtocolDialogResponseC1Ev": fn(Ptr) -> ();
    dialog_response_select = "_ZN17storeservicescore22ProtocolDialogResponse17setSelectedButtonERKNSt6__ndk110shared_ptrINS_14ProtocolButtonEEE": fn(Ptr, SharedRef) -> ();
    presentation_dialog_response = "_ZN20androidstoreservices28AndroidPresentationInterface28handleProtocolDialogResponseERKlRKNSt6__ndk110shared_ptrIN17storeservicescore22ProtocolDialogResponseEEE": fn(Ptr, *const i64, SharedRef) -> ();
    credentials_title = "_ZNK17storeservicescore18CredentialsRequest5titleEv": fn(Ptr) -> Ptr;
    credentials_message = "_ZNK17storeservicescore18CredentialsRequest7messageEv": fn(Ptr) -> Ptr;
    credentials_needs_code = "_ZNK17storeservicescore18CredentialsRequest28requiresHSA2VerificationCodeEv": fn(Ptr) -> u8;
    credentials_response_new = "_ZN17storeservicescore19CredentialsResponseC1Ev": fn(Ptr) -> ();
    credentials_response_user = "_ZN17storeservicescore19CredentialsResponse11setUserNameERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    credentials_response_password = "_ZN17storeservicescore19CredentialsResponse11setPasswordERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    credentials_response_type = "_ZN17storeservicescore19CredentialsResponse15setResponseTypeENS0_12ResponseTypeE": fn(Ptr, c_int) -> ();
    presentation_credentials_response = "_ZN20androidstoreservices28AndroidPresentationInterface25handleCredentialsResponseERKNSt6__ndk110shared_ptrIN17storeservicescore19CredentialsResponseEEE": fn(Ptr, SharedRef) -> ();

    authenticate_shared = "_ZNSt6__ndk110shared_ptrIN17storeservicescore16AuthenticateFlowEE11make_sharedIJRNS0_INS1_14RequestContextEEEEEES3_DpOT_": fn(SharedRef) -> Returned<SharedPtr>;
    authenticate_run = "_ZN17storeservicescore16AuthenticateFlow3runEv": fn(Ptr) -> ();
    authenticate_response = "_ZNK17storeservicescore16AuthenticateFlow8responseEv": fn(Ptr) -> SharedRef;
    authenticate_type = "_ZNK17storeservicescore20AuthenticateResponse12responseTypeEv": fn(Ptr) -> c_int;
    authenticate_message = "_ZNK17storeservicescore20AuthenticateResponse15customerMessageEv": fn(Ptr) -> Ptr;
    authenticate_error = "_ZNK17storeservicescore20AuthenticateResponse5errorEv": fn(Ptr) -> SharedRef;
    error_code = "_ZNK17storeservicescore19StoreErrorCondition9errorCodeEv": fn(Ptr) -> Ptr;
    error_text = "_ZNK17storeservicescore19StoreErrorCondition4whatEv": fn(Ptr) -> Ptr;

    http_message_new = "_ZN13mediaplatform11HTTPMessageC2ENSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEES7_": fn(Ptr, *mut Str<'static>, *mut Str<'static>) -> ();
    http_message_header = "_ZN13mediaplatform11HTTPMessage9setHeaderERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEES9_": fn(Ptr, StrRef<'_>, StrRef<'_>) -> ();
    http_message_body = "_ZN13mediaplatform11HTTPMessage11setBodyDataEPcm": fn(Ptr, Ptr, c_ulong) -> ();
    url_request_new = "_ZN17storeservicescore10URLRequestC2ERKNSt6__ndk110shared_ptrIN13mediaplatform11HTTPMessageEEERKNS2_INS_14RequestContextEEE": fn(Ptr, SharedRef, SharedRef) -> ();
    url_request_parameter = "_ZN17storeservicescore10URLRequest19setRequestParameterERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEES9_": fn(Ptr, StrRef<'_>, StrRef<'_>) -> ();
    url_request_run = "_ZN17storeservicescore10URLRequest3runEv": fn(Ptr) -> ();
    url_request_error = "_ZNK17storeservicescore10URLRequest5errorEv": fn(Ptr) -> SharedRef;
    url_request_response = "_ZNK17storeservicescore10URLRequest8responseEv": fn(Ptr) -> SharedRef;
    url_response_message = "_ZNK17storeservicescore11URLResponse18underlyingResponseEv": fn(Ptr) -> SharedRef;

    lease_new = "_ZN22SVPlaybackLeaseManagerC2ERKNSt6__ndk18functionIFvRKiEEERKNS1_IFvRKNS0_10shared_ptrIN17storeservicescore19StoreErrorConditionEEEEEE": fn(Ptr, *const crate::cxx::Function, *const crate::cxx::Function) -> ();
    lease_automatic = "_ZN22SVPlaybackLeaseManager25refreshLeaseAutomaticallyERKb": fn(Ptr, *const u8) -> ();
    lease_request = "_ZN22SVPlaybackLeaseManager12requestLeaseERKb": fn(Ptr, *const u8) -> ();
    lease_asset = "_ZN22SVPlaybackLeaseManager12requestAssetERKmRKNSt6__ndk16vectorINS2_12basic_stringIcNS2_11char_traitsIcEENS2_9allocatorIcEEEENS7_IS9_EEEERKb": fn(Ptr, *const c_ulong, *const Vector, *const u8) -> Returned<SharedPtr>;
    asset_valid = "_ZNK23SVPlaybackAssetResponse13hasValidAssetEv": fn(Ptr) -> u8;
    asset_error_code = "_ZNK23SVPlaybackAssetResponse9errorCodeEv": fn(Ptr) -> Ptr;
    asset_error_message = "_ZNK23SVPlaybackAssetResponse12errorMessageEv": fn(Ptr) -> Ptr;
    asset_shared = "_ZNK23SVPlaybackAssetResponse13playbackAssetEv": fn(Ptr) -> SharedRef;
    asset_url = "_ZNK17storeservicescore13PlaybackAsset9URLStringEv": fn(Ptr) -> Returned<Str<'static>>;
    purchase_new = "_ZN17storeservicescore15PurchaseRequestC2ERKNSt6__ndk110shared_ptrINS_14RequestContextEEE": fn(Ptr, SharedRef) -> ();
    purchase_dialogs = "_ZN17storeservicescore15PurchaseRequest23setProcessDialogActionsEb": fn(Ptr, c_int) -> ();
    purchase_bag_key = "_ZN17storeservicescore15PurchaseRequest12setURLBagKeyERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    purchase_parameters = "_ZN17storeservicescore15PurchaseRequest16setBuyParametersERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(Ptr, StrRef<'_>) -> ();
    purchase_run = "_ZN17storeservicescore15PurchaseRequest3runEv": fn(Ptr) -> ();
    purchase_response = "_ZNK17storeservicescore15PurchaseRequest8responseEv": fn(Ptr) -> SharedRef;
    purchase_error = "_ZN17storeservicescore16PurchaseResponse5errorEv": fn(Ptr) -> SharedRef;
    purchase_items = "_ZNK17storeservicescore16PurchaseResponse5itemsEv": fn(Ptr) -> Vector;
    purchase_assets = "_ZNK17storeservicescore12PurchaseItem6assetsEv": fn(Ptr) -> Vector;
    purchase_asset_url = "_ZNK17storeservicescore13PurchaseAsset3URLEv": fn(Ptr) -> Returned<Str<'static>>;
    purchase_asset_sinfs = "_ZNK17storeservicescore13PurchaseAsset5sinfsEv": fn(Ptr) -> Vector;
    playback_asset_sinfs = "_ZNK17storeservicescore13PlaybackAsset5sinfsEv": fn(Ptr) -> Vector;
    sinf_data = "_ZNK17storeservicescore12FairPlaySinf8sinfDataEv": fn(Ptr) -> SharedRef;
    sinf2_data = "_ZNK17storeservicescore12FairPlaySinf9sinf2DataEv": fn(Ptr) -> SharedRef;

    foothill_shared = "_ZN21SVFootHillSessionCtrl8instanceEv": fn() -> Ptr;
    foothill_reset = "_ZN21SVFootHillSessionCtrl16resetAllContextsEv": fn(Ptr) -> ();
    foothill_key = "_ZN21SVFootHillSessionCtrl16getPersistentKeyERKNSt6__ndk112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEES8_S8_S8_S8_S8_S8_S8_": fn(Ptr, StrRef<'_>, StrRef<'_>, StrRef<'_>, StrRef<'_>, StrRef<'_>, StrRef<'_>, StrRef<'_>, StrRef<'_>) -> Returned<SharedPtr>;
    foothill_context = "_ZN21SVFootHillSessionCtrl14decryptContextERKNSt6__ndk112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEERKN11SVDecryptor15SVDecryptorTypeERKb": fn(Ptr, Ptr, *const c_int, *const u8) -> Returned<SharedPtr>;
    foothill_kd = "_ZNK18SVFootHillPContext9kdContextEv": fn(Ptr) -> *const Ptr;
    decrypt_sample = "NfcRKVnxuKZy04KWbdFu71Ou": fn(Ptr, c_uint, *mut u8, *mut u8, usize) -> c_long;

    file_decryptor_create = "_ZN18SVDecryptorFactory6createERKN11SVDecryptor15SVDecryptorTypeEPKhRKjS5_S7_RKNS0_20SVDecryptorTrackTypeERKbSC_": fn(*const c_int, *const u8, *const c_uint, *const u8, *const c_uint, *const c_int, *const u8, *const u8) -> Returned<SharedPtr>;
    file_decrypt_sample = "_ZN17SVSampleDecryptor13decryptSampleEPKhRKjPj": fn(Ptr, *mut u8, *const c_uint, *mut c_uint) -> ();
}
