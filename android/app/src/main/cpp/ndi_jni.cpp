// JNI bridge for the NDI Android SDK.
//
// The Java side owns discovery, source caching and UI state. This file owns the
// NDI runtime, the finder and receiver threads, and the Surface renderer.

#include <jni.h>

#include <android/log.h>
#include <android/native_window.h>
#include <android/native_window_jni.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <mutex>
#include <sstream>
#include <string>
#include <thread>
#include <vector>

#include "Processing.NDI.Lib.h"

#define LOG_TAG "NdiViewer"
#define LOGI(...) __android_log_print(ANDROID_LOG_INFO, LOG_TAG, __VA_ARGS__)
#define LOGE(...) __android_log_print(ANDROID_LOG_ERROR, LOG_TAG, __VA_ARGS__)

namespace {

using namespace std::chrono;

// ---------------------------------------------------------------------------
// Runtime
// ---------------------------------------------------------------------------

struct Runtime {
    void* library = nullptr;
    const NDIlib_v6_3* api = nullptr;
    std::string version;
    std::string short_version;
    std::string api_era;
    bool initialized = false;
    std::mutex mutex;
};

Runtime g_runtime;

std::string last_token(const std::string& text) {
    size_t end = text.find_last_not_of(" \t\r\n");
    if (end == std::string::npos) {
        return text;
    }
    size_t start = text.find_last_of(" \t\r\n", end);
    return text.substr(start == std::string::npos ? 0 : start + 1,
                       end - (start == std::string::npos ? 0 : start + 1) + 1);
}

bool ensure_runtime(std::string& error) {
    std::lock_guard<std::mutex> lock(g_runtime.mutex);
    if (g_runtime.initialized) {
        return true;
    }

    void* lib = dlopen("libndi.so", RTLD_NOW | RTLD_GLOBAL);
    if (!lib) {
        const char* dl_error = dlerror();
        error = dl_error ? dl_error : "could not load libndi.so";
        return false;
    }

    using LoadFn = const NDIlib_v6_3* (*)();
    struct Loader {
        const char* symbol;
        const char* era;
    };
    const Loader loaders[] = {
        {"NDIlib_v6_3_load", "6.3"},
        {"NDIlib_v6_load", "6"},
        {"NDIlib_v5_load", "5"},
    };

    const NDIlib_v6_3* api = nullptr;
    std::string era;
    for (const auto& loader : loaders) {
        auto fn = reinterpret_cast<LoadFn>(dlsym(lib, loader.symbol));
        if (!fn) {
            continue;
        }
        api = fn();
        if (api) {
            era = loader.era;
            break;
        }
    }

    if (!api) {
        error = "libndi.so does not expose a supported NDI API";
        dlclose(lib);
        return false;
    }

    if (!api->initialize) {
        error = "NDI runtime has no initialize entry";
        dlclose(lib);
        return false;
    }
    if (!api->initialize()) {
        error = "NDIlib_initialize() failed";
        dlclose(lib);
        return false;
    }

    g_runtime.library = lib;
    g_runtime.api = api;
    g_runtime.api_era = era;
    g_runtime.version = "unknown";
    if (api->version) {
        const char* v = api->version();
        if (v) {
            g_runtime.version = v;
        }
    }
    g_runtime.short_version = last_token(g_runtime.version);
    g_runtime.initialized = true;
    LOGI("NDI runtime %s (API %s)", g_runtime.version.c_str(), g_runtime.api_era.c_str());
    return true;
}

std::string hx_support() {
    if (g_runtime.api_era == "6.3" || g_runtime.api_era == "6") {
        return "HX2/HX3 decoded by the NDI runtime";
    }
    return "HX2 if provided by the runtime; HX3 requires NDI 6";
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

std::string to_string(JNIEnv* env, jstring value) {
    if (!value) {
        return {};
    }
    const char* chars = env->GetStringUTFChars(value, nullptr);
    std::string result = chars ? chars : "";
    if (chars) {
        env->ReleaseStringUTFChars(value, chars);
    }
    return result;
}

jstring to_jstring(JNIEnv* env, const std::string& value) {
    return env->NewStringUTF(value.c_str());
}

void throw_illegal_state(JNIEnv* env, const std::string& message) {
    jclass cls = env->FindClass("java/lang/IllegalStateException");
    if (cls) {
        env->ThrowNew(cls, message.c_str());
    }
}

std::string json_escape(const std::string& text, size_t limit = 2048) {
    std::string out;
    out.reserve(std::min(text.size(), limit) + 16);
    for (size_t i = 0; i < text.size() && i < limit; ++i) {
        unsigned char c = static_cast<unsigned char>(text[i]);
        switch (c) {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (c < 0x20) {
                    char buf[8];
                    std::snprintf(buf, sizeof(buf), "\\u%04x", c);
                    out += buf;
                } else {
                    out += static_cast<char>(c);
                }
        }
    }
    return out;
}

const char* fourcc_name(uint32_t fourcc) {
    switch (fourcc) {
        case NDIlib_FourCC_video_type_UYVY: return "UYVY";
        case NDIlib_FourCC_video_type_UYVA: return "UYVA";
        case NDIlib_FourCC_video_type_P216: return "P216";
        case NDIlib_FourCC_video_type_PA16: return "PA16";
        case NDIlib_FourCC_video_type_YV12: return "YV12";
        case NDIlib_FourCC_video_type_I420: return "I420";
        case NDIlib_FourCC_video_type_NV12: return "NV12";
        case NDIlib_FourCC_video_type_BGRA: return "BGRA";
        case NDIlib_FourCC_video_type_BGRX: return "BGRX";
        case NDIlib_FourCC_video_type_RGBA: return "RGBA";
        case NDIlib_FourCC_video_type_RGBX: return "RGBX";
        case NDIlib_FourCC_audio_type_FLTP: return "FLTP";
        default: return "unknown";
    }
}

const char* frame_format_name(NDIlib_frame_format_type_e format) {
    switch (format) {
        case NDIlib_frame_format_type_progressive: return "progressive";
        case NDIlib_frame_format_type_interleaved: return "interleaved";
        case NDIlib_frame_format_type_field_0: return "field 0";
        case NDIlib_frame_format_type_field_1: return "field 1";
        default: return "unknown";
    }
}

inline int clamp_u8(int value) {
    return value < 0 ? 0 : (value > 255 ? 255 : value);
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

struct Discovery {
    std::mutex mutex;
    NDIlib_find_instance_t finder = nullptr;
    bool show_local = true;
    std::string groups;
    std::string extra_ips;
};

Discovery g_discovery;

void destroy_finder_locked() {
    if (g_discovery.finder && g_runtime.api && g_runtime.api->find_destroy) {
        g_runtime.api->find_destroy(g_discovery.finder);
    }
    g_discovery.finder = nullptr;
}

} // namespace

// ---------------------------------------------------------------------------
// JNI: discovery
// ---------------------------------------------------------------------------

extern "C" JNIEXPORT jstring JNICALL
Java_com_example_ndiviewer_NdiDiscovery_nativeRuntimeInfo(JNIEnv* env, jclass) {
    std::string error;
    if (!ensure_runtime(error)) {
        throw_illegal_state(env, error);
        return nullptr;
    }
    std::lock_guard<std::mutex> lock(g_runtime.mutex);
    std::ostringstream json;
    json << "{"
         << "\"version\":\"" << json_escape(g_runtime.version) << "\","
         << "\"short_version\":\"" << json_escape(g_runtime.short_version) << "\","
         << "\"api\":\"" << json_escape(g_runtime.api_era) << "\","
         << "\"hx\":\"" << json_escape(hx_support()) << "\","
         << "\"protocol\":\"NDI transport (TCP / UDP / RUDP / multicast) negotiated by the runtime\""
         << "}";
    return to_jstring(env, json.str());
}

extern "C" JNIEXPORT void JNICALL
Java_com_example_ndiviewer_NdiDiscovery_nativeSetConfigDir(
    JNIEnv* env, jclass, jstring dir) {
    if (!dir) {
        unsetenv("NDI_CONFIG_DIR");
        return;
    }
    std::string value = to_string(env, dir);
    if (value.empty()) {
        unsetenv("NDI_CONFIG_DIR");
    } else {
        setenv("NDI_CONFIG_DIR", value.c_str(), 1);
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_example_ndiviewer_NdiDiscovery_nativeStartDiscovery(
    JNIEnv* env, jclass, jboolean show_local, jstring groups, jstring extra_ips) {
    std::string error;
    if (!ensure_runtime(error)) {
        throw_illegal_state(env, error);
        return;
    }

    std::lock_guard<std::mutex> lock(g_discovery.mutex);
    destroy_finder_locked();

    g_discovery.show_local = show_local;
    g_discovery.groups = to_string(env, groups);
    g_discovery.extra_ips = to_string(env, extra_ips);

    NDIlib_find_create_t settings{};
    settings.show_local_sources = show_local;
    settings.p_groups = g_discovery.groups.empty() ? nullptr : g_discovery.groups.c_str();
    settings.p_extra_ips = g_discovery.extra_ips.empty() ? nullptr : g_discovery.extra_ips.c_str();

    if (!g_runtime.api->find_create_v2) {
        throw_illegal_state(env, "NDI runtime has no find_create_v2");
        return;
    }
    g_discovery.finder = g_runtime.api->find_create_v2(&settings);
    if (!g_discovery.finder) {
        throw_illegal_state(env, "NDIlib_find_create_v2() returned null");
    }
}

extern "C" JNIEXPORT jobjectArray JNICALL
Java_com_example_ndiviewer_NdiDiscovery_nativePollSources(
    JNIEnv* env, jclass, jint timeout_ms) {
    jclass string_class = env->FindClass("java/lang/String");
    if (!string_class) {
        return nullptr;
    }

    std::vector<std::pair<std::string, std::string>> sources;
    {
        std::lock_guard<std::mutex> lock(g_discovery.mutex);
        if (g_discovery.finder && g_runtime.api) {
            if (g_runtime.api->find_wait_for_sources) {
                g_runtime.api->find_wait_for_sources(
                    g_discovery.finder, timeout_ms < 0 ? 0 : static_cast<uint32_t>(timeout_ms));
            }
            uint32_t count = 0;
            const NDIlib_source_t* list = g_runtime.api->find_get_current_sources
                ? g_runtime.api->find_get_current_sources(g_discovery.finder, &count)
                : nullptr;
            if (list) {
                for (uint32_t i = 0; i < count; ++i) {
                    std::string name = list[i].p_ndi_name ? list[i].p_ndi_name : "";
                    std::string url;
                    if (list[i].p_url_address) {
                        url = list[i].p_url_address;
                    }
                    if (!name.empty()) {
                        sources.emplace_back(std::move(name), std::move(url));
                    }
                }
            }
        }
    }

    jobjectArray result = env->NewObjectArray(
        static_cast<jsize>(sources.size() * 2), string_class, nullptr);
    if (!result) {
        return nullptr;
    }
    for (size_t i = 0; i < sources.size(); ++i) {
        jstring name = env->NewStringUTF(sources[i].first.c_str());
        jstring url = env->NewStringUTF(sources[i].second.c_str());
        env->SetObjectArrayElement(result, static_cast<jsize>(i * 2), name);
        env->SetObjectArrayElement(result, static_cast<jsize>(i * 2 + 1), url);
        env->DeleteLocalRef(name);
        env->DeleteLocalRef(url);
    }
    return result;
}

extern "C" JNIEXPORT void JNICALL
Java_com_example_ndiviewer_NdiDiscovery_nativeStopDiscovery(JNIEnv*, jclass) {
    std::lock_guard<std::mutex> lock(g_discovery.mutex);
    destroy_finder_locked();
}

// ---------------------------------------------------------------------------
// Player
// ---------------------------------------------------------------------------

namespace {

struct YuvTables {
    int y[256];
    int rv[256];
    int gu[256];
    int gv[256];
    int bu[256];
};

YuvTables make_yuv_tables(bool full_range) {
    // BT.709 coefficients, scaled so that the result can be shifted by 10.
    const double rv = 1.5748;
    const double gu = -0.187324;
    const double gv = -0.468124;
    const double bu = 1.8556;
    const double y_scale = full_range ? 1.0 : 255.0 / 219.0;
    const double c_scale = (full_range ? 1.0 : 255.0 / 224.0) * 1024.0;

    YuvTables t{};
    for (int i = 0; i < 256; ++i) {
        double y = full_range ? i : (i - 16) * y_scale;
        t.y[i] = clamp_u8(static_cast<int>(std::lround(y)));
        double c = i - 128.0;
        t.rv[i] = static_cast<int>(std::lround(rv * c * c_scale));
        t.gu[i] = static_cast<int>(std::lround(gu * c * c_scale));
        t.gv[i] = static_cast<int>(std::lround(gv * c * c_scale));
        t.bu[i] = static_cast<int>(std::lround(bu * c * c_scale));
    }
    return t;
}

struct Player {
    const NDIlib_v6_3* api = nullptr;
    NDIlib_recv_instance_t receiver = nullptr;
    std::string display_name;
    std::string connect_name;
    std::string connect_url;
    int color_format = 0;
    int bandwidth = 0;
    std::atomic<int> render_width{0};
    std::atomic<int> render_height{0};

    ANativeWindow* window = nullptr;
    std::mutex window_mutex;
    int geometry_width = 0;
    int geometry_height = 0;
    std::atomic<bool> has_window{false};
    std::atomic<bool> running{false};
    std::thread thread;

    std::mutex stats_mutex;
    int width = 0;
    int height = 0;
    int fps_n = 0;
    int fps_d = 0;
    float aspect = 0.0f;
    uint32_t fourcc = 0;
    uint32_t audio_fourcc = 0;
    int audio_rate = 0;
    int audio_channels = 0;
    NDIlib_frame_format_type_e frame_format =
        NDIlib_frame_format_type_progressive;
    int64_t video_frames = 0;
    int64_t audio_frames = 0;
    int64_t dropped_video = 0;
    int connections = 0;
    int queue_video = 0;
    int queue_audio = 0;
    double mbps = 0.0;
    int64_t bytes = 0;
    std::string error;
    std::string metadata;
    steady_clock::time_point started = steady_clock::now();
    steady_clock::time_point last_bitrate = steady_clock::now();
    int64_t last_bitrate_bytes = 0;
    bool render_error_reported = false;
};

void set_error(Player* player, const std::string& message) {
    std::lock_guard<std::mutex> lock(player->stats_mutex);
    player->error = message;
}

NDIlib_recv_instance_t create_receiver(Player* player) {
    if (!g_runtime.api || !g_runtime.api->recv_create_v3) {
        return nullptr;
    }

    NDIlib_recv_create_v3_t settings{};
    settings.source_to_connect_to.p_ndi_name =
        player->connect_name.empty() ? nullptr : player->connect_name.c_str();
    settings.source_to_connect_to.p_url_address =
        player->connect_url.empty() ? nullptr : player->connect_url.c_str();

    switch (player->color_format) {
        case 0:
            settings.color_format = NDIlib_recv_color_format_RGBX_RGBA;
            break;
        case 1:
            settings.color_format = NDIlib_recv_color_format_BGRX_BGRA;
            break;
        case 2:
            settings.color_format = NDIlib_recv_color_format_UYVY_RGBA;
            break;
        default:
            settings.color_format = NDIlib_recv_color_format_fastest;
            break;
    }
    settings.bandwidth = player->bandwidth == 1
        ? NDIlib_recv_bandwidth_lowest
        : NDIlib_recv_bandwidth_highest;
    settings.allow_video_fields = false;
    settings.p_ndi_recv_name = "ndi-viewer-android";

    NDIlib_recv_instance_t receiver = g_runtime.api->recv_create_v3(&settings);
    if (receiver && g_runtime.api->recv_set_tally) {
        NDIlib_tally_t tally{};
        tally.on_program = true;
        tally.on_preview = false;
        g_runtime.api->recv_set_tally(receiver, &tally);
    }
    return receiver;
}

void destroy_receiver(Player* player) {
    if (player->receiver && g_runtime.api && g_runtime.api->recv_destroy) {
        if (g_runtime.api->recv_set_tally) {
            NDIlib_tally_t tally{};
            tally.on_program = false;
            tally.on_preview = false;
            g_runtime.api->recv_set_tally(player->receiver, &tally);
        }
        g_runtime.api->recv_destroy(player->receiver);
    }
    player->receiver = nullptr;
}

void render_rgba(Player* player, const NDIlib_video_frame_v2_t& video) {
    std::lock_guard<std::mutex> window_lock(player->window_mutex);
    if (!player->window) {
        return;
    }

    static YuvTables tables = make_yuv_tables(false);

    const int width = video.xres;
    const int height = video.yres;
    if (width <= 0 || height <= 0 || !video.p_data) {
        return;
    }

    int out_width = width;
    int out_height = height;
    const int cap_width = player->render_width.load(std::memory_order_relaxed);
    const int cap_height = player->render_height.load(std::memory_order_relaxed);
    if (cap_width > 0 && cap_height > 0) {
        const double sx = static_cast<double>(cap_width) / width;
        const double sy = static_cast<double>(cap_height) / height;
        const double scale = std::min(1.0, std::min(sx, sy));
        if (scale < 1.0) {
            out_width = std::max(1, static_cast<int>(std::lround(width * scale)));
            out_height = std::max(1, static_cast<int>(std::lround(height * scale)));
        }
    }

    if (player->geometry_width != out_width || player->geometry_height != out_height) {
        if (ANativeWindow_setBuffersGeometry(
                player->window, out_width, out_height, WINDOW_FORMAT_RGBA_8888) != 0) {
            static std::atomic<int> geometry_fail_logs{0};
            if (geometry_fail_logs.fetch_add(1) < 3) {
                LOGE("ANativeWindow_setBuffersGeometry failed");
            }
            return;
        }
        player->geometry_width = out_width;
        player->geometry_height = out_height;
    }

    ANativeWindow_Buffer buffer{};
    if (ANativeWindow_lock(player->window, &buffer, nullptr) != 0) {
        static std::atomic<int> lock_fail_logs{0};
        if (lock_fail_logs.fetch_add(1) < 3) {
            LOGE("ANativeWindow_lock failed");
        }
        return;
    }

    const uint8_t* src = video.p_data;
    const uint32_t format = video.FourCC;
    const bool packed_422 = format == NDIlib_FourCC_video_type_UYVY
        || format == NDIlib_FourCC_video_type_UYVA;
    const int src_stride = video.line_stride_in_bytes > 0
        ? video.line_stride_in_bytes
        : (packed_422 ? width * 2 : width * 4);
    const int dst_stride = buffer.stride * 4;
    uint8_t* dst = static_cast<uint8_t*>(buffer.bits);
    const bool is_rgba = format == NDIlib_FourCC_video_type_RGBA
        || format == NDIlib_FourCC_video_type_RGBX;
    const bool is_bgra = format == NDIlib_FourCC_video_type_BGRA
        || format == NDIlib_FourCC_video_type_BGRX;

    if (is_rgba || is_bgra) {
        for (int dy = 0; dy < out_height; ++dy) {
            const int sy = static_cast<int>(
                static_cast<long long>(dy) * height / out_height);
            const uint8_t* s = src + static_cast<size_t>(sy) * src_stride;
            uint8_t* d = dst + static_cast<size_t>(dy) * dst_stride;
            for (int dx = 0; dx < out_width; ++dx) {
                const int sx = static_cast<int>(
                    static_cast<long long>(dx) * width / out_width);
                const uint8_t* p = s + static_cast<size_t>(sx) * 4;
                const size_t o = static_cast<size_t>(dx) * 4;
                if (is_rgba) {
                    d[o + 0] = p[0];
                    d[o + 1] = p[1];
                    d[o + 2] = p[2];
                    d[o + 3] = p[3];
                } else {
                    d[o + 0] = p[2];
                    d[o + 1] = p[1];
                    d[o + 2] = p[0];
                    d[o + 3] = p[3];
                }
            }
        }
    } else if (format == NDIlib_FourCC_video_type_UYVY
        || format == NDIlib_FourCC_video_type_UYVA) {
        const bool has_alpha = format == NDIlib_FourCC_video_type_UYVA;
        const uint8_t* alpha_plane = src + static_cast<size_t>(src_stride) * height;
        const int alpha_stride = std::max(width, src_stride / 2);

        for (int dy = 0; dy < out_height; ++dy) {
            const int sy = static_cast<int>(
                static_cast<long long>(dy) * height / out_height);
            const uint8_t* s = src + static_cast<size_t>(sy) * src_stride;
            const uint8_t* arow = alpha_plane + static_cast<size_t>(sy) * alpha_stride;
            uint8_t* d = dst + static_cast<size_t>(dy) * dst_stride;
            for (int dx = 0; dx < out_width; ++dx) {
                const int sx = static_cast<int>(
                    static_cast<long long>(dx) * width / out_width);
                const int pair = sx & ~1;
                const int u = s[pair * 2 + 0];
                const int y = s[pair * 2 + ((sx & 1) ? 3 : 1)];
                const int v = s[pair * 2 + 2];
                const int yy = tables.y[y];
                int r = clamp_u8(yy + (tables.rv[v] >> 10));
                int g = clamp_u8(yy + ((tables.gu[u] + tables.gv[v]) >> 10));
                int b = clamp_u8(yy + (tables.bu[u] >> 10));
                int a = has_alpha ? arow[sx] : 255;
                if (has_alpha) {
                    r = r * a / 255;
                    g = g * a / 255;
                    b = b * a / 255;
                }
                const size_t o = static_cast<size_t>(dx) * 4;
                d[o + 0] = static_cast<uint8_t>(r);
                d[o + 1] = static_cast<uint8_t>(g);
                d[o + 2] = static_cast<uint8_t>(b);
                d[o + 3] = 255;
            }
        }
    } else {
        std::lock_guard<std::mutex> stats_lock(player->stats_mutex);
        if (!player->render_error_reported) {
            player->render_error_reported = true;
            player->error = std::string("unsupported render format ") + fourcc_name(format)
                + "; select RGBA in settings";
        }
    }

    ANativeWindow_unlockAndPost(player->window);
}

void update_receiver_stats(Player* player, const NDIlib_v6_3* api) {
    if (!player->receiver) {
        return;
    }
    NDIlib_recv_performance_t total{};
    NDIlib_recv_performance_t dropped{};
    NDIlib_recv_queue_t queue{};
    int connections = 0;
    if (api->recv_get_performance) {
        api->recv_get_performance(player->receiver, &total, &dropped);
    }
    if (api->recv_get_queue) {
        api->recv_get_queue(player->receiver, &queue);
    }
    if (api->recv_get_no_connections) {
        connections = api->recv_get_no_connections(player->receiver);
    }

    std::lock_guard<std::mutex> lock(player->stats_mutex);
    player->video_frames = total.video_frames;
    player->audio_frames = total.audio_frames;
    player->dropped_video = dropped.video_frames;
    player->queue_video = queue.video_frames;
    player->queue_audio = queue.audio_frames;
    player->connections = connections;

    auto now = steady_clock::now();
    double elapsed = duration_cast<duration<double>>(now - player->last_bitrate).count();
    if (elapsed >= 0.5) {
        int64_t delta = player->bytes - player->last_bitrate_bytes;
        player->mbps = (delta * 8.0) / (elapsed * 1.0e6);
        player->last_bitrate = now;
        player->last_bitrate_bytes = player->bytes;
    }
}

void receiver_loop(Player* player) {
    const NDIlib_v6_3* api = player->api;
    auto last_stats = steady_clock::now();

    while (player->running.load(std::memory_order_relaxed)) {
        if (!player->receiver) {
            std::this_thread::sleep_for(std::chrono::milliseconds(100));
            continue;
        }

        NDIlib_video_frame_v2_t video{};
        NDIlib_audio_frame_v3_t audio{};
        NDIlib_metadata_frame_t metadata{};

        NDIlib_frame_type_e type = NDIlib_frame_type_none;
        if (api->recv_capture_v3) {
            type = api->recv_capture_v3(
                player->receiver, &video, &audio, &metadata, 100);
        }

        switch (type) {
            case NDIlib_frame_type_video: {
                {
                    std::lock_guard<std::mutex> lock(player->stats_mutex);
                    player->width = video.xres;
                    player->height = video.yres;
                    player->fps_n = video.frame_rate_N;
                    player->fps_d = video.frame_rate_D;
                    player->aspect = video.picture_aspect_ratio;
                    player->fourcc = video.FourCC;
                    player->frame_format = video.frame_format_type;
                    player->bytes += static_cast<int64_t>(std::max(0, video.line_stride_in_bytes))
                        * std::max(0, video.yres);
                }
                render_rgba(player, video);
                if (api->recv_free_video_v2) {
                    api->recv_free_video_v2(player->receiver, &video);
                }
                break;
            }
            case NDIlib_frame_type_audio: {
                {
                    std::lock_guard<std::mutex> lock(player->stats_mutex);
                    player->audio_rate = audio.sample_rate;
                    player->audio_channels = audio.no_channels;
                    player->audio_fourcc = audio.FourCC;
                    player->bytes += static_cast<int64_t>(std::max(0, audio.channel_stride_in_bytes))
                        * std::max(0, audio.no_channels);
                }
                if (api->recv_free_audio_v3) {
                    api->recv_free_audio_v3(player->receiver, &audio);
                }
                break;
            }
            case NDIlib_frame_type_metadata: {
                if (metadata.p_data) {
                    std::lock_guard<std::mutex> lock(player->stats_mutex);
                    player->metadata = metadata.p_data;
                }
                if (api->recv_free_metadata) {
                    api->recv_free_metadata(player->receiver, &metadata);
                }
                break;
            }
            case NDIlib_frame_type_error: {
                set_error(player, "NDI receive error");
                break;
            }
            default:
                break;
        }

        auto now = steady_clock::now();
        if (now - last_stats >= std::chrono::milliseconds(500)) {
            last_stats = now;
            update_receiver_stats(player, api);
        }
    }
}

std::string player_status_json(Player* player) {
    std::string runtime;
    std::string api_era;
    std::string hx;
    {
        std::lock_guard<std::mutex> lock(g_runtime.mutex);
        runtime = g_runtime.version;
        api_era = g_runtime.api_era;
        hx = hx_support();
    }

    std::lock_guard<std::mutex> lock(player->stats_mutex);
    double fps = player->fps_d > 0
        ? static_cast<double>(player->fps_n) / player->fps_d
        : 0.0;
    auto elapsed = duration_cast<duration<double>>(steady_clock::now() - player->started).count();

    std::ostringstream json;
    json.setf(std::ios::fixed);
    json.precision(2);
    json << "{"
         << "\"runtime\":\"" << json_escape(runtime) << "\","
         << "\"api\":\"" << json_escape(api_era) << "\","
         << "\"hx\":\"" << json_escape(hx) << "\","
         << "\"protocol\":\"" << (api_era == "5"
                ? "NDI transport (TCP / UDP / RUDP / multicast) negotiated by the NDI 5 runtime; HX3 requires NDI 6"
                : "NDI transport (TCP / UDP / RUDP / multicast) negotiated by the runtime; HX2/HX3 decoded by NDI 6") << "\","
         << "\"source\":\"" << json_escape(player->display_name) << "\","
         << "\"source_name\":\"" << json_escape(player->connect_name) << "\","
         << "\"source_url\":\"" << json_escape(player->connect_url) << "\","
         << "\"connections\":" << player->connections << ","
         << "\"width\":" << player->width << ","
         << "\"height\":" << player->height << ","
         << "\"fps\":" << fps << ","
         << "\"fps_n\":" << player->fps_n << ","
         << "\"fps_d\":" << player->fps_d << ","
         << "\"fourcc\":\"" << fourcc_name(player->fourcc) << "\","
         << "\"fourcc_hex\":\"0x" << std::hex << player->fourcc << std::dec << "\","
         << "\"frame_format\":\"" << frame_format_name(player->frame_format) << "\","
         << "\"aspect\":" << player->aspect << ","
         << "\"audio_rate\":" << player->audio_rate << ","
         << "\"audio_channels\":" << player->audio_channels << ","
         << "\"audio_fourcc\":\"" << fourcc_name(player->audio_fourcc) << "\","
         << "\"video_frames\":" << player->video_frames << ","
         << "\"audio_frames\":" << player->audio_frames << ","
         << "\"dropped_video\":" << player->dropped_video << ","
         << "\"queue_video\":" << player->queue_video << ","
         << "\"queue_audio\":" << player->queue_audio << ","
         << "\"mbps\":" << player->mbps << ","
         << "\"total_bytes\":" << player->bytes << ","
         << "\"render_width\":" << player->render_width.load(std::memory_order_relaxed) << ","
         << "\"render_height\":" << player->render_height.load(std::memory_order_relaxed) << ","
         << "\"elapsed\":" << elapsed << ","
         << "\"rendering\":" << (player->has_window.load() ? "true" : "false") << ","
         << "\"error\":\"" << json_escape(player->error) << "\","
         << "\"metadata\":\"" << json_escape(player->metadata, 512) << "\""
         << "}";
    return json.str();
}

} // namespace

extern "C" JNIEXPORT jlong JNICALL
Java_com_example_ndiviewer_NdiPlayer_nativeCreate(
    JNIEnv* env, jclass, jstring name, jstring url, jint color_format, jint bandwidth) {
    std::string error;
    if (!ensure_runtime(error)) {
        throw_illegal_state(env, error);
        return 0;
    }

    auto* player = new Player();
    player->api = g_runtime.api;
    player->connect_name = to_string(env, name);
    player->connect_url = to_string(env, url);
    player->display_name = !player->connect_name.empty()
        ? player->connect_name
        : player->connect_url;
    player->color_format = color_format;
    player->bandwidth = bandwidth;

    player->receiver = create_receiver(player);
    if (!player->receiver) {
        delete player;
        throw_illegal_state(env, "NDI receiver could not be created");
        return 0;
    }
    player->started = steady_clock::now();
    player->last_bitrate = player->started;
    LOGI("receiver created for %s", player->display_name.c_str());
    return reinterpret_cast<jlong>(player);
}

extern "C" JNIEXPORT void JNICALL
Java_com_example_ndiviewer_NdiPlayer_nativeStart(
    JNIEnv* env, jclass, jlong handle, jobject surface) {
    auto* player = reinterpret_cast<Player*>(handle);
    if (!player) {
        throw_illegal_state(env, "invalid player handle");
        return;
    }
    if (player->running.exchange(true)) {
        return;
    }

    ANativeWindow* window = surface ? ANativeWindow_fromSurface(env, surface) : nullptr;
    {
        std::lock_guard<std::mutex> lock(player->window_mutex);
        if (player->window) {
            ANativeWindow_release(player->window);
        }
        player->window = window;
        player->geometry_width = 0;
        player->geometry_height = 0;
        player->has_window = window != nullptr;
    }

    if (!window) {
        player->running = false;
        throw_illegal_state(env, "could not obtain a native window from the Surface");
        return;
    }

    try {
        player->thread = std::thread(receiver_loop, player);
    } catch (const std::exception& e) {
        player->running = false;
        {
            std::lock_guard<std::mutex> lock(player->window_mutex);
            ANativeWindow_release(player->window);
            player->window = nullptr;
            player->has_window = false;
        }
        throw_illegal_state(env, std::string("could not start receiver thread: ") + e.what());
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_example_ndiviewer_NdiPlayer_nativeStop(JNIEnv*, jclass, jlong handle) {
    auto* player = reinterpret_cast<Player*>(handle);
    if (!player) {
        return;
    }
    player->running.store(false, std::memory_order_relaxed);
    if (player->thread.joinable()) {
        player->thread.join();
    }
    std::lock_guard<std::mutex> lock(player->window_mutex);
    if (player->window) {
        ANativeWindow_release(player->window);
        player->window = nullptr;
    }
    player->has_window = false;
}

extern "C" JNIEXPORT void JNICALL
Java_com_example_ndiviewer_NdiPlayer_nativeSetRenderSize(
    JNIEnv*, jclass, jlong handle, jint width, jint height) {
    auto* player = reinterpret_cast<Player*>(handle);
    if (!player) {
        return;
    }
    player->render_width.store(std::max(0, static_cast<int>(width)),
        std::memory_order_relaxed);
    player->render_height.store(std::max(0, static_cast<int>(height)),
        std::memory_order_relaxed);
}

extern "C" JNIEXPORT void JNICALL
Java_com_example_ndiviewer_NdiPlayer_nativeDestroy(JNIEnv*, jclass, jlong handle) {
    auto* player = reinterpret_cast<Player*>(handle);
    if (!player) {
        return;
    }
    player->running.store(false, std::memory_order_relaxed);
    if (player->thread.joinable()) {
        player->thread.join();
    }
    {
        std::lock_guard<std::mutex> lock(player->window_mutex);
        if (player->window) {
            ANativeWindow_release(player->window);
            player->window = nullptr;
        }
        player->has_window = false;
    }
    destroy_receiver(player);
    delete player;
}

extern "C" JNIEXPORT jstring JNICALL
Java_com_example_ndiviewer_NdiPlayer_nativeStatus(JNIEnv* env, jclass, jlong handle) {
    auto* player = reinterpret_cast<Player*>(handle);
    if (!player) {
        return to_jstring(env, "{}");
    }
    return to_jstring(env, player_status_json(player));
}
