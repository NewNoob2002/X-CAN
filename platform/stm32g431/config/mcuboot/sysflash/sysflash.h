#ifndef XCAN_SYSFLASH_H
#define XCAN_SYSFLASH_H

/* 只有一个 App 分区，MCUboot 头文件要求这些名称存在。 */
#define FLASH_AREA_IMAGE_PRIMARY(x)   0
#define FLASH_AREA_IMAGE_SECONDARY(x) 0
#define FLASH_AREA_IMAGE_SCRATCH      0

#endif
