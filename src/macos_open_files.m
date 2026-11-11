#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#import <Foundation/Foundation.h>

#include <arpa/inet.h>
#include <fcntl.h>
#include <limits.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

static NSString *queuePath;

static BOOL writeAll(int descriptor, const void *bytes, size_t length) {
    const uint8_t *cursor = bytes;
    while (length > 0) {
        ssize_t written = write(descriptor, cursor, length);
        if (written <= 0) {
            return NO;
        }
        cursor += written;
        length -= (size_t)written;
    }
    return YES;
}

static void enqueuePath(NSString *path) {
    NSData *encodedPath = [path dataUsingEncoding:NSUTF8StringEncoding];
    if (encodedPath.length == 0 || encodedPath.length > 1024 * 1024) {
        return;
    }

    int descriptor = open(queuePath.fileSystemRepresentation,
                          O_CREAT | O_WRONLY | O_APPEND | O_NOFOLLOW,
                          0600);
    if (descriptor < 0) {
        return;
    }

    uint32_t length = htonl((uint32_t)encodedPath.length);
    writeAll(descriptor, &length, sizeof(length));
    writeAll(descriptor, encodedPath.bytes, encodedPath.length);
    close(descriptor);
}

@interface ComicViewerOpenFilesHandler : NSObject
- (void)registerAppleEventHandler:(NSNotification *)notification;
- (void)handleOpenFiles:(NSAppleEventDescriptor *)event
         withReplyEvent:(NSAppleEventDescriptor *)reply;
@end

static __strong ComicViewerOpenFilesHandler *eventHandler;

static void registerAppleEventHandler(ComicViewerOpenFilesHandler *handler) {
    [[NSAppleEventManager sharedAppleEventManager]
        setEventHandler:handler
           andSelector:@selector(handleOpenFiles:withReplyEvent:)
         forEventClass:kCoreEventClass
            andEventID:kAEOpenDocuments];
}

@implementation ComicViewerOpenFilesHandler

- (void)registerAppleEventHandler:(NSNotification *)notification {
    (void)notification;
    registerAppleEventHandler(self);
}

- (void)handleOpenFiles:(NSAppleEventDescriptor *)event
         withReplyEvent:(NSAppleEventDescriptor *)reply {
    (void)reply;
    NSAppleEventDescriptor *files = [event paramDescriptorForKeyword:keyDirectObject];
    if (files == nil) {
        return;
    }

    NSInteger count = files.descriptorType == typeAEList ? files.numberOfItems : 1;
    for (NSInteger index = 1; index <= count; index++) {
        NSAppleEventDescriptor *file = files.descriptorType == typeAEList
            ? [files descriptorAtIndex:index]
            : files;
        NSURL *url = [file coerceToDescriptorType:typeFileURL].fileURLValue;
        if (url.isFileURL) {
            enqueuePath(url.path);
        }
    }
    [[NSApplication sharedApplication] replyToOpenOrPrint:NSApplicationDelegateReplySuccess];
}

@end

__attribute__((constructor))
void comic_viewer_open_files_init(void) {
    @autoreleasepool {
        char path[PATH_MAX];
        snprintf(path, sizeof(path), "/tmp/comic-viewer-open-%d.queue", getpid());
        queuePath = [NSString stringWithUTF8String:path];
        setenv("COMIC_VIEWER_OPEN_QUEUE", queuePath.fileSystemRepresentation, 1);
                [[NSFileManager defaultManager] createFileAtPath:queuePath
                                                                                             contents:[NSData data]
                                                                                         attributes:@{NSFilePosixPermissions: @0600}];
                eventHandler = [ComicViewerOpenFilesHandler new];
                registerAppleEventHandler(eventHandler);
                [[NSNotificationCenter defaultCenter]
                        addObserver:eventHandler
                             selector:@selector(registerAppleEventHandler:)
                                     name:NSApplicationWillFinishLaunchingNotification
                                 object:nil];
                [[NSNotificationCenter defaultCenter]
                        addObserver:eventHandler
                             selector:@selector(registerAppleEventHandler:)
                                     name:NSApplicationDidFinishLaunchingNotification
                                 object:nil];
    }
}