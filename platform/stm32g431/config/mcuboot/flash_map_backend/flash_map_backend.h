#ifndef XCAN_FLASH_MAP_BACKEND_H
#define XCAN_FLASH_MAP_BACKEND_H

#include <stdint.h>

/** MCUboot 校验代码使用的分区视图，只读。 */
struct flash_area
{
    uint32_t fa_off;
    uint32_t fa_size;
};

struct flash_sector
{
    uint32_t fs_off;
    uint32_t fs_size;
};

static inline uint32_t flash_area_get_off(struct flash_area const * p_area)
{
    return p_area->fa_off;
}

static inline uint32_t flash_area_get_size(struct flash_area const * p_area)
{
    return p_area->fa_size;
}

static inline uint32_t flash_sector_get_off(struct flash_sector const * p_sector)
{
    return p_sector->fs_off;
}

static inline uint32_t flash_sector_get_size(struct flash_sector const * p_sector)
{
    return p_sector->fs_size;
}

/** @return 0 表示成功；越界或双位 ECC 错误时返回非 0。由 driver/bus/image_verify.c 实现。 */
int flash_area_read(struct flash_area const * p_area, uint32_t offset, void * p_data, uint32_t length);

#endif
