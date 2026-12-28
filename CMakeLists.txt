cmake_minimum_required(VERSION 3.22)
project(x_can LANGUAGES C ASM)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)
set(CMAKE_C_FLAGS_DEBUG "-Og -g3")
set(CMAKE_C_FLAGS_RELEASE "-Os -DNDEBUG")
set(CMAKE_EXPORT_COMPILE_COMMANDS ON)
find_package(Python3 REQUIRED COMPONENTS Interpreter)

set(platform_dir "${CMAKE_CURRENT_SOURCE_DIR}/platform/stm32g431")
set(freertos_dir "${CMAKE_CURRENT_SOURCE_DIR}/middleware/freertos")
set(linker_dir "${platform_dir}/linker")
set(size_check "${CMAKE_CURRENT_SOURCE_DIR}/tools/check_size.py")

add_custom_target(arch_lint ALL
    COMMAND Python3::Interpreter "${CMAKE_CURRENT_SOURCE_DIR}/tools/arch_lint.py"
        --root "${CMAKE_CURRENT_SOURCE_DIR}"
    VERBATIM
)

add_library(stm32g431 INTERFACE)
target_compile_definitions(stm32g431 INTERFACE STM32G431xx)
target_include_directories(stm32g431 SYSTEM INTERFACE
    "${platform_dir}/cmsis/core/Include"
    "${platform_dir}/cmsis/device/Include"
)
target_include_directories(stm32g431 INTERFACE "${platform_dir}/startup")

add_library(stm32g431_ll INTERFACE)
target_link_libraries(stm32g431_ll INTERFACE stm32g431)
target_include_directories(stm32g431_ll SYSTEM INTERFACE "${platform_dir}/ll/Inc")

add_library(stm32g431_startup OBJECT
    "${platform_dir}/startup/startup.c"
    "${platform_dir}/startup/vectors.S"
)
target_link_libraries(stm32g431_startup PRIVATE stm32g431_ll)
target_compile_options(stm32g431_startup PRIVATE -Wall -Wextra -Werror
    $<$<COMPILE_LANGUAGE:C>:-mgeneral-regs-only>
)

add_library(freertos STATIC
    "${freertos_dir}/tasks.c"
    "${freertos_dir}/list.c"
    "${freertos_dir}/portable/GCC/ARM_CM4F/port.c"
)
target_include_directories(freertos SYSTEM PUBLIC
    "${freertos_dir}/include"
    "${freertos_dir}/portable/GCC/ARM_CM4F"
)
target_include_directories(freertos PUBLIC "${platform_dir}/config")
target_link_libraries(freertos PUBLIC stm32g431)

add_library(xcan_interface INTERFACE)
target_include_directories(xcan_interface INTERFACE "${CMAKE_CURRENT_SOURCE_DIR}/interface")

add_library(osal STATIC osal/osal.c)
target_link_libraries(osal PUBLIC xcan_interface PRIVATE freertos)
target_compile_options(osal PRIVATE -Wall -Wextra -Werror)

add_library(lib STATIC lib/byte_order.c lib/debounce.c lib/ring_buffer.c)
target_include_directories(lib PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/lib")
target_compile_options(lib PRIVATE -Wall -Wextra -Werror)

add_library(led_policy STATIC module/health/led_policy.c)
target_include_directories(led_policy PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/module/health")
target_link_libraries(led_policy PRIVATE xcan_interface lib)
target_compile_options(led_policy PRIVATE -Wall -Wextra -Werror)

add_library(bsp STATIC bsp/board_safe.S bsp/board_io.c bsp/board_clock.c)
target_include_directories(bsp PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/bsp")
target_link_libraries(bsp PUBLIC xcan_interface PRIVATE stm32g431)
target_compile_options(bsp PRIVATE -Wall -Wextra -Werror)

add_library(uart_log STATIC driver/bus/uart_log.c)
target_include_directories(uart_log PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/driver/bus")
target_link_libraries(uart_log PRIVATE stm32g431 lib)
target_compile_options(uart_log PRIVATE -Wall -Wextra -Werror)

function(xcan_image target source layout flash_kib)
    set(script "${linker_dir}/${layout}.ld")
    set(map_file "${CMAKE_CURRENT_BINARY_DIR}/${target}.map")

    add_executable(${target} "${source}" $<TARGET_OBJECTS:stm32g431_startup>)
    target_link_libraries(${target} PRIVATE bsp)
    add_dependencies(${target} arch_lint)
    set_target_properties(${target} PROPERTIES SUFFIX ".elf")
    target_compile_options(${target} PRIVATE -Wall -Wextra -Werror)
    target_link_options(${target} PRIVATE -nostartfiles
        "LINKER:--gc-sections,-L,${linker_dir},-T,${script},-Map,${map_file}"
    )
    set_property(TARGET ${target} APPEND PROPERTY LINK_DEPENDS
        "${script}" "${linker_dir}/image.ld" "${size_check}"
    )
    add_custom_command(TARGET ${target} POST_BUILD
        BYPRODUCTS "${map_file}"
        COMMAND Python3::Interpreter "${size_check}" "${CMAKE_OBJDUMP}"
            $<TARGET_FILE:${target}> --flash-kib "${flash_kib}" ${ARGN}
        VERBATIM
    )
endfunction()

xcan_image(xcan_boot app/boot/main.c boot 40)
xcan_image(xcan_app app/fw/main.c app 62 --ram-kib 26 --flash-reserved 512)
target_include_directories(xcan_app PRIVATE "${platform_dir}/startup")
target_link_libraries(xcan_app PRIVATE osal uart_log led_policy lib)

# CherryUSB 只编译设备核心和 fsdev 端口；vendor 源不加 -Werror。
set(cherryusb_dir "${CMAKE_CURRENT_SOURCE_DIR}/middleware/cherryusb")
add_library(cherryusb STATIC
    "${cherryusb_dir}/core/usbd_core.c"
    "${cherryusb_dir}/port/fsdev/usb_dc_fsdev.c"
)
target_include_directories(cherryusb SYSTEM PUBLIC
    "${cherryusb_dir}/common"
    "${cherryusb_dir}/core"
)
target_include_directories(cherryusb PUBLIC "${platform_dir}/config")
target_include_directories(cherryusb PRIVATE "${platform_dir}/startup")
target_compile_options(cherryusb PRIVATE
    -include "${CMAKE_CURRENT_SOURCE_DIR}/driver/bus/usb_assert.h"
)

add_library(usb_cherry STATIC
    driver/bus/usb_cherry.c
    driver/bus/usb_setup_filter.c
)
target_include_directories(usb_cherry PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/driver/bus")
target_include_directories(usb_cherry PRIVATE "${platform_dir}/startup")
target_link_libraries(usb_cherry PUBLIC xcan_interface PRIVATE cherryusb stm32g431)
target_compile_options(usb_cherry PRIVATE -Wall -Wextra -Werror)
# 上游缺陷由 usb_cherry.c 中的 __wrap_ 函数处理，链接使用者必须带上这些选项。
target_link_options(usb_cherry INTERFACE
    "LINKER:--wrap=usbd_ep_set_stall"
    "LINKER:--wrap=usbd_ep_clear_stall"
    "LINKER:--wrap=usbd_ep_is_stalled"
    "LINKER:--wrap=usbd_event_ep0_setup_complete_handler"
    "LINKER:--wrap=usbd_event_ep_out_complete_handler"
)

add_library(usb_desc_app STATIC driver/bus/usb_descriptors.c)
target_include_directories(usb_desc_app PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/driver/bus")
target_link_libraries(usb_desc_app PUBLIC xcan_interface)
target_compile_options(usb_desc_app PRIVATE -Wall -Wextra -Werror)

add_library(usb_desc_boot STATIC driver/bus/usb_descriptors_boot.c)
target_include_directories(usb_desc_boot PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/driver/bus")
target_link_libraries(usb_desc_boot PUBLIC xcan_interface)
target_compile_options(usb_desc_boot PRIVATE -Wall -Wextra -Werror)

add_library(flash STATIC driver/bus/flash.c driver/bus/flash_logic.c)
target_include_directories(flash PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/driver/bus")
target_link_libraries(flash PUBLIC xcan_interface PRIVATE stm32g431)
target_compile_options(flash PRIVATE -Wall -Wextra -Werror -mgeneral-regs-only)

add_library(crc STATIC driver/bus/crc.c)
target_include_directories(crc PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/driver/bus")
target_link_libraries(crc PUBLIC xcan_interface PRIVATE stm32g431)
target_compile_options(crc PRIVATE -Wall -Wextra -Werror)

add_library(watchdog STATIC driver/bus/watchdog.c)
target_include_directories(watchdog PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/driver/bus")
target_link_libraries(watchdog PUBLIC xcan_interface PRIVATE stm32g431)
target_compile_options(watchdog PRIVATE -Wall -Wextra -Werror)

add_library(boot_handoff STATIC driver/bus/boot_handoff.c driver/bus/boot_handoff_logic.c)
target_include_directories(boot_handoff PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/driver/bus")
target_link_libraries(boot_handoff PUBLIC xcan_interface PRIVATE stm32g431)
target_compile_options(boot_handoff PRIVATE -Wall -Wextra -Werror)

add_library(gs_usb STATIC module/gs_usb/gs_usb.c)
target_include_directories(gs_usb PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/module/gs_usb")
target_link_libraries(gs_usb PUBLIC xcan_interface PRIVATE lib)
target_compile_options(gs_usb PRIVATE -Wall -Wextra -Werror)

add_library(ctrl_proto STATIC module/ctrl_proto/ctrl_proto.c)
target_include_directories(ctrl_proto PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/module/ctrl_proto")
target_link_libraries(ctrl_proto PUBLIC xcan_interface PRIVATE lib)
target_compile_options(ctrl_proto PRIVATE -Wall -Wextra -Werror)

add_library(inject_policy STATIC module/inject/inject_policy.c)
target_include_directories(inject_policy PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/module/inject")
target_link_libraries(inject_policy PUBLIC xcan_interface PRIVATE lib)
target_compile_options(inject_policy PRIVATE -Wall -Wextra -Werror)

add_library(fdcan STATIC driver/bus/fdcan.c driver/bus/fdcan_logic.c driver/bus/can_timestamp.c)
target_include_directories(fdcan PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/driver/bus")
target_link_libraries(fdcan PUBLIC xcan_interface PRIVATE stm32g431 bsp)
target_compile_options(fdcan PRIVATE -Wall -Wextra -Werror -mgeneral-regs-only)

add_library(inject_driver STATIC driver/bus/inject.c driver/bus/inject_logic.c)
target_include_directories(inject_driver PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/driver/bus")
target_link_libraries(inject_driver PUBLIC xcan_interface PRIVATE stm32g431 bsp)
target_compile_options(inject_driver PRIVATE -Wall -Wextra -Werror -mgeneral-regs-only)

add_library(can_diag STATIC module/can_diag/can_diag.c)
target_include_directories(can_diag PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/module/can_diag")
target_link_libraries(can_diag PUBLIC xcan_interface)
target_compile_options(can_diag PRIVATE -Wall -Wextra -Werror)

# MCUboot 只编译镜像校验所需的源文件；vendor 源不加 -Werror。
option(XCAN_RELEASE_KEY "Embed the release public key in Boot instead of the public development key" OFF)
set(mcuboot_dir "${CMAKE_CURRENT_SOURCE_DIR}/middleware/mcuboot")
add_library(mcuboot STATIC
    "${mcuboot_dir}/boot/bootutil/src/bootutil_find_key.c"
    "${mcuboot_dir}/boot/bootutil/src/bootutil_img_hash.c"
    "${mcuboot_dir}/boot/bootutil/src/fault_injection_hardening.c"
    "${mcuboot_dir}/boot/bootutil/src/image_ecdsa.c"
    "${mcuboot_dir}/boot/bootutil/src/image_validate.c"
    "${mcuboot_dir}/boot/bootutil/src/tlv.c"
    "${mcuboot_dir}/ext/mbedtls-asn1/src/asn1parse.c"
    "${mcuboot_dir}/ext/mbedtls-asn1/src/platform_util.c"
    "${mcuboot_dir}/ext/tinycrypt/lib/source/ecc.c"
    "${mcuboot_dir}/ext/tinycrypt/lib/source/ecc_dsa.c"
    "${mcuboot_dir}/ext/tinycrypt/lib/source/ecc_platform_specific.c"
    "${mcuboot_dir}/ext/tinycrypt/lib/source/sha256.c"
    "${mcuboot_dir}/ext/tinycrypt/lib/source/utils.c"
)
target_include_directories(mcuboot SYSTEM PUBLIC
    "${mcuboot_dir}/boot/bootutil/include"
    "${mcuboot_dir}/boot/bootutil/src"
    "${mcuboot_dir}/ext/mbedtls-asn1/include"
    "${mcuboot_dir}/ext/tinycrypt/lib/include"
)
target_include_directories(mcuboot PUBLIC "${platform_dir}/config/mcuboot")

add_library(image_verify STATIC
    driver/bus/image_verify.c
    driver/bus/image_key_$<IF:$<BOOL:${XCAN_RELEASE_KEY}>,release,dev>.c
)
target_link_libraries(image_verify PUBLIC xcan_interface PRIVATE mcuboot)
# MCUboot 的 fih_ret 本身带 volatile，用作返回类型时必然触发该警告。
target_compile_options(image_verify PRIVATE -Wall -Wextra -Werror -Wno-ignored-qualifiers)

add_library(boot_policy STATIC module/boot_policy/boot_policy.c)
target_include_directories(boot_policy PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/module/boot_policy")
target_compile_options(boot_policy PRIVATE -Wall -Wextra -Werror)

add_library(config_store STATIC module/config_store/config_store.c)
target_include_directories(config_store PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/module/config_store")
target_link_libraries(config_store PRIVATE xcan_interface lib)
target_compile_options(config_store PRIVATE -Wall -Wextra -Werror)

add_library(fw_update STATIC module/fw_update/fw_update.c)
target_include_directories(fw_update PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/module/fw_update")
target_link_libraries(fw_update PUBLIC xcan_interface PRIVATE lib)
target_compile_options(fw_update PRIVATE -Wall -Wextra -Werror)

target_sources(xcan_app PRIVATE app/fw/app_health.c app/fw/can_task.c app/fw/usb_can_link.c)
target_link_libraries(xcan_app PRIVATE gs_usb ctrl_proto inject_policy can_diag usb_cherry usb_desc_app
    fdcan inject_driver watchdog boot_handoff
)

target_sources(xcan_boot PRIVATE "${platform_dir}/startup/launch.c")
target_include_directories(xcan_boot PRIVATE "${platform_dir}/startup")
target_link_libraries(xcan_boot PRIVATE stm32g431 usb_cherry usb_desc_boot watchdog boot_handoff
    image_verify boot_policy config_store fw_update flash crc
)
