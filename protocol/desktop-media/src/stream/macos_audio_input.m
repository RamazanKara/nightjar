// CoreAudio input-channel discovery for macOS multi-input microphones.
// Queries public AudioObject properties for channel count, element names, and preferred channel
// labels so Nightjar can pick a specific input and exclude labelled loopbacks before mono mixdown.
// Compiled with `-fobjc-arc -Wall -Werror -mmacosx-version-min=13.0`.

#import <CoreAudio/CoreAudio.h>
#import <Foundation/Foundation.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

static uint32_t nj_count_input_channels(AudioDeviceID device_id) {
    if (device_id == kAudioObjectUnknown) {
        return 0;
    }
    AudioObjectPropertyAddress addr = {
        kAudioDevicePropertyStreamConfiguration,
        kAudioDevicePropertyScopeInput,
        kAudioObjectPropertyElementMain,
    };
    UInt32 size = 0;
    OSStatus status = AudioObjectGetPropertyDataSize(device_id, &addr, 0, NULL, &size);
    if (status != noErr || size < sizeof(AudioBufferList)) {
        return 0;
    }
    AudioBufferList *list = (AudioBufferList *)malloc(size);
    if (!list) {
        return 0;
    }
    status = AudioObjectGetPropertyData(device_id, &addr, 0, NULL, &size, list);
    uint32_t total = 0;
    if (status == noErr) {
        for (UInt32 i = 0; i < list->mNumberBuffers; i++) {
            total += list->mBuffers[i].mNumberChannels;
        }
    }
    free(list);
    return total;
}

static bool nj_copy_device_name(AudioDeviceID device_id, NSString *__autoreleasing *out_name) {
    AudioObjectPropertyAddress addr = {
        kAudioObjectPropertyName,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    CFStringRef name_ref = NULL;
    UInt32 size = (UInt32)sizeof(name_ref);
    OSStatus status = AudioObjectGetPropertyData(device_id, &addr, 0, NULL, &size, &name_ref);
    if (status != noErr || !name_ref) {
        return false;
    }
    *out_name = CFBridgingRelease(name_ref);
    return true;
}

// Returns the CoreAudio input AudioDeviceID matching `name_utf8`, or the default input device when
// `name_utf8` is NULL or empty. Returns 0 when not found.
uint32_t nj_macos_input_device_id(const char *name_utf8) {
    @autoreleasepool {
        if (!name_utf8 || name_utf8[0] == '\0') {
            AudioObjectPropertyAddress addr = {
                kAudioHardwarePropertyDefaultInputDevice,
                kAudioObjectPropertyScopeGlobal,
                kAudioObjectPropertyElementMain,
            };
            AudioDeviceID device_id = kAudioObjectUnknown;
            UInt32 size = (UInt32)sizeof(device_id);
            OSStatus status = AudioObjectGetPropertyData(
                kAudioObjectSystemObject, &addr, 0, NULL, &size, &device_id);
            return (status == noErr) ? (uint32_t)device_id : 0;
        }

        NSString *wanted = [NSString stringWithUTF8String:name_utf8];
        if (!wanted || wanted.length == 0) {
            return 0;
        }

        AudioObjectPropertyAddress addr = {
            kAudioHardwarePropertyDevices,
            kAudioObjectPropertyScopeGlobal,
            kAudioObjectPropertyElementMain,
        };
        UInt32 size = 0;
        OSStatus status = AudioObjectGetPropertyDataSize(
            kAudioObjectSystemObject, &addr, 0, NULL, &size);
        if (status != noErr || size < sizeof(AudioDeviceID)) {
            return 0;
        }
        UInt32 count = size / (UInt32)sizeof(AudioDeviceID);
        AudioDeviceID *devices = (AudioDeviceID *)malloc(size);
        if (!devices) {
            return 0;
        }
        status = AudioObjectGetPropertyData(
            kAudioObjectSystemObject, &addr, 0, NULL, &size, devices);
        uint32_t found = 0;
        if (status == noErr) {
            for (UInt32 i = 0; i < count; i++) {
                if (nj_count_input_channels(devices[i]) == 0) {
                    continue;
                }
                NSString *name = nil;
                if (nj_copy_device_name(devices[i], &name) && [name isEqualToString:wanted]) {
                    found = (uint32_t)devices[i];
                    break;
                }
            }
        }
        free(devices);
        return found;
    }
}

// Returns the number of input channels reported by CoreAudio for `device_id`.
uint32_t nj_macos_input_channel_count(uint32_t device_id) {
    return nj_count_input_channels((AudioDeviceID)device_id);
}

// Copies the device's UTF-8 name into `name_buf`. Returns true on success.
bool nj_macos_input_device_name(uint32_t device_id, char *name_buf, size_t name_buf_len) {
    if (!name_buf || name_buf_len == 0) {
        return false;
    }
    name_buf[0] = '\0';
    if (device_id == 0) {
        return false;
    }
    @autoreleasepool {
        NSString *name = nil;
        if (!nj_copy_device_name((AudioDeviceID)device_id, &name) || !name) {
            return false;
        }
        const char *utf8 = name.UTF8String;
        if (!utf8) {
            return false;
        }
        strlcpy(name_buf, utf8, name_buf_len);
        return true;
    }
}

// Fetches the element name (may be empty) and preferred AudioChannelLabel for a 1-based input
// channel of `device_id`. Returns false if `index_1based` is outside the device's input count.
bool nj_macos_input_channel_info(
    uint32_t device_id,
    uint32_t index_1based,
    char *name_buf,
    size_t name_buf_len,
    uint32_t *out_label
) {
    if (name_buf && name_buf_len > 0) {
        name_buf[0] = '\0';
    }
    if (out_label) {
        *out_label = 0;
    }
    if (device_id == 0 || index_1based == 0) {
        return false;
    }
    uint32_t count = nj_count_input_channels((AudioDeviceID)device_id);
    if (index_1based > count) {
        return false;
    }
    @autoreleasepool {
        if (name_buf && name_buf_len > 0) {
            AudioObjectPropertyAddress name_addr = {
                kAudioObjectPropertyElementName,
                kAudioObjectPropertyScopeInput,
                (AudioObjectPropertyElement)index_1based,
            };
            if (AudioObjectHasProperty((AudioDeviceID)device_id, &name_addr)) {
                CFStringRef name_ref = NULL;
                UInt32 size = (UInt32)sizeof(name_ref);
                OSStatus status = AudioObjectGetPropertyData(
                    (AudioDeviceID)device_id, &name_addr, 0, NULL, &size, &name_ref);
                if (status == noErr && name_ref) {
                    NSString *name = CFBridgingRelease(name_ref);
                    const char *utf8 = name.UTF8String;
                    if (utf8) {
                        strlcpy(name_buf, utf8, name_buf_len);
                    }
                }
            }
        }

        if (out_label) {
            AudioObjectPropertyAddress layout_addr = {
                kAudioDevicePropertyPreferredChannelLayout,
                kAudioDevicePropertyScopeInput,
                kAudioObjectPropertyElementMain,
            };
            if (AudioObjectHasProperty((AudioDeviceID)device_id, &layout_addr)) {
                UInt32 size = 0;
                OSStatus status = AudioObjectGetPropertyDataSize(
                    (AudioDeviceID)device_id, &layout_addr, 0, NULL, &size);
                if (status == noErr && size >= sizeof(AudioChannelLayout)) {
                    AudioChannelLayout *layout = (AudioChannelLayout *)malloc(size);
                    if (layout) {
                        status = AudioObjectGetPropertyData(
                            (AudioDeviceID)device_id, &layout_addr, 0, NULL, &size, layout);
                        if (status == noErr && layout->mNumberChannelDescriptions >= index_1based) {
                            *out_label = (uint32_t)layout->mChannelDescriptions[index_1based - 1]
                                             .mChannelLabel;
                        }
                        free(layout);
                    }
                }
            }
        }
        return true;
    }
}
