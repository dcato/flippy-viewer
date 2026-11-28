//! macOS の「書類を開く」Apple Event（`kAEOpenDocuments`）を受け取る。
//!
//! Finder の「このアプリで開く」や Dock アイコンへのドロップで渡されたファイルは、
//! コマンドライン引数ではなく Apple Event で届く。winit 0.30 はこれを扱わないため、
//! `NSAppleEventManager` に自前のハンドラを登録する。
//!
//! 本体クレートは `unsafe_code = "forbid"` なので、Objective-C ランタイムを触る
//! `unsafe` はこのクレートに閉じ込めている。macOS 以外では [`install`] は何もしない。

use std::path::PathBuf;

/// Apple Event ハンドラを登録する。
///
/// - **メインスレッドで、`eframe::run_native` より前に呼ぶこと。** 起動時に渡された
///   ファイルのイベントは `applicationDidFinishLaunching` より前に届くため、
///   eframe のアプリ生成コールバックの中で呼ぶと取りこぼす。
/// - `on_open` はファイルごとに 1 回、メインスレッド上で呼ばれる。
/// - 登録できたら `true`。macOS 以外、メインスレッド以外、2 回目以降の呼び出しでは `false`。
pub fn install(on_open: impl Fn(PathBuf) + 'static) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::install(Box::new(on_open))
    }
    #[cfg(not(target_os = "macos"))]
    {
        drop(on_open);
        false
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::OnceCell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::PathBuf;

    use objc2::rc::Retained;
    use objc2::runtime::NSObject;
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_app_kit::{
        NSApplicationDidFinishLaunchingNotification, NSApplicationWillFinishLaunchingNotification,
    };
    use objc2_foundation::{
        NSAppleEventDescriptor, NSAppleEventManager, NSInteger, NSNotification,
        NSNotificationCenter, NSNotificationName,
    };

    /// Carbon の四文字コード（`AEEventClass` / `AEEventID` / `AEKeyword` / `DescType` はすべて u32）。
    /// `objc2-core-services` を依存に加えないため、型付きのバインディングではなく
    /// `msg_send!` に u32 で渡している。
    const fn four_cc(code: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*code)
    }
    const K_CORE_EVENT_CLASS: u32 = four_cc(b"aevt");
    const K_AE_OPEN_DOCUMENTS: u32 = four_cc(b"odoc");
    const KEY_DIRECT_OBJECT: u32 = four_cc(b"----");
    const TYPE_AE_LIST: u32 = four_cc(b"list");
    const TYPE_FILE_URL: u32 = four_cc(b"furl");

    type OnOpen = Box<dyn Fn(PathBuf)>;

    pub struct Ivars {
        on_open: OnOpen,
    }

    define_class!(
        // SAFETY:
        // - スーパークラスの NSObject にサブクラス化の要件はない。
        // - `OpenDocumentsHandler` は `Drop` を実装していない。
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "FlippyViewerOpenDocumentsHandler"]
        #[ivars = Ivars]
        pub struct OpenDocumentsHandler;

        impl OpenDocumentsHandler {
            // SAFETY: シグネチャは NSAppleEventManager が要求する
            // `- (void)handleEvent:(NSAppleEventDescriptor *)event withReplyEvent:(NSAppleEventDescriptor *)reply` に一致する。
            #[unsafe(method(handleOpenDocuments:withReplyEvent:))]
            fn handle_open_documents(
                &self,
                event: &NSAppleEventDescriptor,
                _reply: &NSAppleEventDescriptor,
            ) {
                // panic を Objective-C 側へ伝播させない（アプリごと落ちるため）。
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    for path in file_paths(event) {
                        (self.ivars().on_open)(path);
                    }
                }));
            }

            // SAFETY: NSNotificationCenter のオブザーバとして正しいシグネチャ
            // `- (void)method:(NSNotification *)notification`。
            #[unsafe(method(reregisterHandler:))]
            fn reregister_handler(&self, _notification: &NSNotification) {
                register_event_handler(self);
            }
        }
    );

    thread_local! {
        /// NSAppleEventManager も NSNotificationCenter もオブザーバを保持しないので、ここで生かしておく。
        static HANDLER: OnceCell<Retained<OpenDocumentsHandler>> = const { OnceCell::new() };
    }

    pub fn install(on_open: OnOpen) -> bool {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        HANDLER.with(|cell| {
            if cell.get().is_some() {
                return false;
            }
            let handler = mtm
                .alloc::<OpenDocumentsHandler>()
                .set_ivars(Ivars { on_open });
            // SAFETY: NSObject の `init` を呼ぶだけ。ivars は設定済み。
            let handler: Retained<OpenDocumentsHandler> =
                unsafe { msg_send![super(handler), init] };

            register_event_handler(&handler);

            // AppKit は起動処理の中で既定の Apple Event ハンドラを入れ直すことがあるため、
            // 起動の各段階でもう一度登録し、自分のハンドラが最後に残るようにする。
            // （起動時に渡されたファイルは WillFinish と DidFinish の間に届く）
            let center = NSNotificationCenter::defaultCenter();
            // SAFETY: AppKit が提供する定数を読むだけ。
            let names: [&NSNotificationName; 2] = unsafe {
                [
                    NSApplicationWillFinishLaunchingNotification,
                    NSApplicationDidFinishLaunchingNotification,
                ]
            };
            for name in names {
                // SAFETY: `handler` は `reregisterHandler:` を実装しており、
                // HANDLER に保持されるのでプロセス終了まで解放されない。
                unsafe {
                    center.addObserver_selector_name_object(
                        &handler,
                        sel!(reregisterHandler:),
                        Some(name),
                        None,
                    );
                }
            }

            let _ = cell.set(handler);
            true
        })
    }

    fn register_event_handler(handler: &OpenDocumentsHandler) {
        let manager = NSAppleEventManager::sharedAppleEventManager();
        // SAFETY: `handler` は `handleOpenDocuments:withReplyEvent:` を実装している。
        // 四文字コードはいずれも u32（Carbon の FourCharCode と同じ表現）。
        unsafe {
            let () = msg_send![
                &*manager,
                setEventHandler: handler,
                andSelector: sel!(handleOpenDocuments:withReplyEvent:),
                forEventClass: K_CORE_EVENT_CLASS,
                andEventID: K_AE_OPEN_DOCUMENTS,
            ];
        }
    }

    /// イベントの直接目的語（ファイルの一覧、または単一のファイル）からパスを取り出す。
    fn file_paths(event: &NSAppleEventDescriptor) -> Vec<PathBuf> {
        // SAFETY: `paramDescriptorForKeyword:` は AEKeyword(u32) を取り、
        // nullable な NSAppleEventDescriptor を返す。
        let files: Option<Retained<NSAppleEventDescriptor>> =
            unsafe { msg_send![event, paramDescriptorForKeyword: KEY_DIRECT_OBJECT] };
        let Some(files) = files else {
            return Vec::new();
        };

        // SAFETY: `descriptorType` は DescType(u32) を返す。
        let descriptor_type: u32 = unsafe { msg_send![&*files, descriptorType] };
        let items: Vec<Retained<NSAppleEventDescriptor>> = if descriptor_type == TYPE_AE_LIST {
            // Apple Event のリストは 1 始まり。
            (1..=files.numberOfItems())
                .filter_map(|index: NSInteger| files.descriptorAtIndex(index))
                .collect()
        } else {
            vec![files]
        };

        items
            .iter()
            .filter_map(|item| {
                // SAFETY: `coerceToDescriptorType:` は DescType(u32) を取り、
                // nullable な NSAppleEventDescriptor を返す。
                let url: Option<Retained<NSAppleEventDescriptor>> =
                    unsafe { msg_send![&**item, coerceToDescriptorType: TYPE_FILE_URL] };
                url?.fileURLValue()?.to_file_path()
            })
            .collect()
    }

    #[cfg(test)]
    mod tests {
        use super::four_cc;

        #[test]
        fn four_char_codes_match_carbon_constants() {
            assert_eq!(four_cc(b"aevt"), 0x6165_7674); // kCoreEventClass
            assert_eq!(four_cc(b"odoc"), 0x6F64_6F63); // kAEOpenDocuments
            assert_eq!(four_cc(b"----"), 0x2D2D_2D2D); // keyDirectObject
        }
    }
}
