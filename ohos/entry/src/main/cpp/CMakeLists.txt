cmake_minimum_required(VERSION 3.16.0)
project(airhand_bridge)

set(NATIVERENDER_ROOT_PATH ${CMAKE_CURRENT_SOURCE_DIR})
set(AIRHAND_OHOS_HEADER_DIR ${CMAKE_CURRENT_SOURCE_DIR}/../../../../native/include)
set(AIRHAND_RUST_SO ${CMAKE_CURRENT_SOURCE_DIR}/../../../libs/${OHOS_ARCH}/libairhand_ohos.so)

add_library(airhand_ohos SHARED IMPORTED)
set_target_properties(airhand_ohos PROPERTIES
    IMPORTED_LOCATION ${AIRHAND_RUST_SO}
    IMPORTED_SONAME "libairhand_ohos.so"
)

add_library(airhand_bridge SHARED
    video_decoder.cpp
    audio_engine.cpp
    session_worker.cpp
    napi_init.cpp
)

target_include_directories(airhand_bridge PRIVATE
    ${NATIVERENDER_ROOT_PATH}
    ${AIRHAND_OHOS_HEADER_DIR}
)

target_link_libraries(airhand_bridge PUBLIC
    airhand_ohos
    libace_napi.z.so
    libhilog_ndk.z.so
    libnative_window.so
    libnative_media_codecbase.so
    libnative_media_core.so
    libnative_media_vdec.so
    libnative_media_acodec.so
    libohaudio.so
)
