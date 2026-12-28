# 固件第三方依赖

| 组件 | 官方上游 | 标签 | 提交 SHA |
| --- | --- | --- | --- |
| Arm CMSIS-Core | https://github.com/ARM-software/CMSIS_5 | `5.9.0` | `2b7495b8535bdcb306dac29b9ded4cfb679d7e5c` |
| MCUboot | https://github.com/mcu-tools/mcuboot | `v2.5.0` | `725d63c9d5bc1bb572d802e7a768daf504186daf` |
| STM32G4 CMSIS Device | https://github.com/STMicroelectronics/cmsis-device-g4 | `v1.2.5` | `84d8c1d2e301e873bccd9f4b9a544f1930f66d42` |
| STM32G4 LL Cortex | https://github.com/STMicroelectronics/stm32g4xx-hal-driver | `v1.2.5` | `d69997c6dcdc2d672afae31fee03713fb033c4a8` |
| CherryUSB | https://github.com/cherry-embedded/CherryUSB | `v1.6.1` | `c9625ffa773ad10b8824d1b5361bca2ccc1f3d1e` |
| FreeRTOS Kernel | https://github.com/FreeRTOS/FreeRTOS-Kernel | `V11.1.0` | `dbf70559b27d39c1fdb68dfb9a32140b6a6777a0` |

各目录保留上游许可证与 M0 所需文件。STM32G4 LL 使用 Cortex 头文件，FreeRTOS 使用任务调度器、链表及 GCC/ARM_CM4F 移植。
CherryUSB 只保留设备核心、所需公共头和 `port/fsdev` 的 `usb_dc_fsdev.c`、`usb_fsdev_reg.h`，原样未改；
上游缺陷在 `driver/bus/usb_cherry.c` 中处理（含链接器 `--wrap`），升级版本时须逐项复核。
MCUboot 只保留 bootutil 的镜像校验源文件、tinycrypt 的 P-256/SHA-256 与 mbedtls 的 ASN.1 解析，原样未改，不含槽管理与升级流程。
`driver/bus/image_verify.c` 自行提供 `flash_area_read`、`bootutil_max_image_size` 和 `boot_fih_memequal`，升级版本时须复核。
