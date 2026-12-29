// The games on the Apple TV's Top Shelf, left for the extension in the folder both share
// (desktop/packaging/tvos/NightjarTopShelf.swift). tvOS lets an app write only to its caches there.
#import <Foundation/Foundation.h>
#import <TVServices/TVServices.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

static NSURL *nj_tv_top_shelf_folder(void) {
    // Whoever signs the app may rename it, and the group with it.
    NSString *app = NSBundle.mainBundle.bundleIdentifier;
    if (!app) {
        return nil;
    }
    NSURL *group = [NSFileManager.defaultManager
        containerURLForSecurityApplicationGroupIdentifier:[@"group." stringByAppendingString:app]];
    return [group URLByAppendingPathComponent:@"Library/Caches/TopShelf" isDirectory:YES];
}

// `games` is a JSON list of {"title", "link", "image"}, where "image" is one of the `count` names in
// `images`, and `pictures` and `lens` hold the bytes kept under them.
// False when the signature came without the shared folder, or nothing could be written.
bool nj_tv_top_shelf_show(const char *games, const char *const *images, const uint8_t *const *pictures,
                          const size_t *lens, size_t count) {
    @autoreleasepool {
        NSURL *folder = nj_tv_top_shelf_folder();
        if (!folder || !games) {
            return false;
        }
        NSFileManager *files = NSFileManager.defaultManager;
        [files createDirectoryAtURL:folder withIntermediateDirectories:YES attributes:nil error:NULL];
        NSData *json = [NSData dataWithBytes:games length:strlen(games)];
        NSURL *list = [folder URLByAppendingPathComponent:@"games.json"];
        NSMutableSet<NSString *> *kept = [NSMutableSet setWithObject:@"games.json"];
        // A picture's name stands for its bytes, so one that is there need not be written again.
        bool wrote = false;
        for (size_t i = 0; i < count; i++) {
            NSString *name = [NSString stringWithUTF8String:images[i]];
            if (!name) {
                return false;
            }
            [kept addObject:name];
            NSURL *poster = [folder URLByAppendingPathComponent:name];
            if ([files fileExistsAtPath:poster.path]) {
                continue;
            }
            if (![[NSData dataWithBytes:pictures[i] length:lens[i]] writeToURL:poster atomically:YES]) {
                return false;
            }
            wrote = true;
        }
        // Mostly the games are still those an earlier run left.
        if (!wrote && [json isEqualToData:[NSData dataWithContentsOfURL:list]]) {
            return true;
        }
        if (![json writeToURL:list atomically:YES]) {
            return false;
        }
        for (NSString *old in [files contentsOfDirectoryAtPath:folder.path error:NULL]) {
            if (![kept containsObject:old]) {
                [files removeItemAtURL:[folder URLByAppendingPathComponent:old] error:NULL];
            }
        }
        [TVTopShelfContentProvider topShelfContentDidChange];
        return true;
    }
}

void nj_tv_top_shelf_clear(void) {
    @autoreleasepool {
        NSURL *folder = nj_tv_top_shelf_folder();
        if (folder && [NSFileManager.defaultManager removeItemAtURL:folder error:NULL]) {
            [TVTopShelfContentProvider topShelfContentDidChange];
        }
    }
}
