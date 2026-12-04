// Small Android NDI test-pattern sender used to exercise the viewer on an
// emulator/device. It is not part of the app.
//
// Build with test/build-sender.sh, push to /data/local/tmp together with
// libndi.so, and run with LD_LIBRARY_PATH set to that directory.

#include <dlfcn.h>
#include <unistd.h>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

#include "Processing.NDI.Lib.h"

int main(int argc, char** argv) {
    int seconds = 300;
    const char* name = "Android NDI Test";
    for (int i = 1; i < argc; ++i) {
        if (std::strcmp(argv[i], "--seconds") == 0 && i + 1 < argc) {
            seconds = std::atoi(argv[++i]);
        } else if (std::strcmp(argv[i], "--name") == 0 && i + 1 < argc) {
            name = argv[++i];
        }
    }

    void* lib = dlopen("libndi.so", RTLD_NOW | RTLD_GLOBAL);
    if (!lib) {
        std::fprintf(stderr, "dlopen libndi.so failed: %s\n", dlerror());
        return 1;
    }

    using LoadFn = const NDIlib_v6_3* (*)();
    auto load = reinterpret_cast<LoadFn>(dlsym(lib, "NDIlib_v6_3_load"));
    if (!load) {
        std::fprintf(stderr, "NDIlib_v6_3_load not found\n");
        return 1;
    }
    const NDIlib_v6_3* api = load();
    if (!api || !api->initialize || !api->initialize()) {
        std::fprintf(stderr, "NDI initialize failed\n");
        return 1;
    }

    NDIlib_send_create_t settings{};
    settings.p_ndi_name = name;
    settings.clock_video = true;
    settings.clock_audio = false;
    NDIlib_send_instance_t sender = api->send_create(&settings);
    if (!sender) {
        std::fprintf(stderr, "send_create failed\n");
        return 1;
    }

    const NDIlib_source_t* source = api->send_get_source_name
        ? api->send_get_source_name(sender)
        : nullptr;
    if (source) {
        std::printf("NDI_SOURCE_NAME=%s\n", source->p_ndi_name ? source->p_ndi_name : "");
        std::printf("NDI_SOURCE_URL=%s\n", source->p_url_address ? source->p_url_address : "");
        std::fflush(stdout);
    }

    const int width = 1280;
    const int height = 720;
    std::vector<uint8_t> frame(static_cast<size_t>(width) * height * 2);
    const uint8_t bars[8][3] = {
        {235, 128, 128}, {210, 16, 146}, {170, 166, 16}, {145, 54, 34},
        {106, 202, 222}, {81, 90, 240}, {41, 240, 110}, {16, 128, 128},
    };

    int frame_index = 0;
    while (seconds <= 0 || frame_index < seconds * 30) {
        int marker = (frame_index * 8) % width;
        for (int y = 0; y < height; ++y) {
            uint8_t* row = frame.data() + static_cast<size_t>(y) * width * 2;
            for (int x = 0; x < width; x += 2) {
                int bar = (x * 8 / width) & 7;
                int u = bars[bar][1];
                int y0 = bars[bar][0];
                int v = bars[bar][2];
                int ramp = y * 24 / height - 12;
                y0 = y0 + ramp < 16 ? 16 : (y0 + ramp > 235 ? 235 : y0 + ramp);
                if (x >= marker && x < marker + 4) {
                    y0 = 235;
                }
                row[x * 2 + 0] = static_cast<uint8_t>(u);
                row[x * 2 + 1] = static_cast<uint8_t>(y0);
                row[x * 2 + 2] = static_cast<uint8_t>(v);
                row[x * 2 + 3] = static_cast<uint8_t>(y0);
            }
        }

        NDIlib_video_frame_v2_t video{};
        video.xres = width;
        video.yres = height;
        video.FourCC = NDIlib_FourCC_video_type_UYVY;
        video.frame_rate_N = 30;
        video.frame_rate_D = 1;
        video.picture_aspect_ratio = 16.0f / 9.0f;
        video.frame_format_type = NDIlib_frame_format_type_progressive;
        video.timecode = NDIlib_send_timecode_synthesize;
        video.p_data = frame.data();
        video.line_stride_in_bytes = width * 2;
        api->send_send_video_v2(sender, &video);

        ++frame_index;
        usleep(1000000 / 30);
    }

    if (api->send_destroy) {
        api->send_destroy(sender);
    }
    return 0;
}
