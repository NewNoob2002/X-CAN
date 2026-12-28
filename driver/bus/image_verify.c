#include "image_if.h"

#include "bootutil/fault_injection_hardening.h"
#include "bootutil/image.h"
#include "bootutil_priv.h"
#include "flash_if.h"

#include <stddef.h>

/* 与 linker/app.ld 预留的镜像头长度一致。 */
#define APP_HEADER_SIZE 0x200U
#define VECTOR_HEAD_WORDS 2U
#define VECTOR_TABLE_SIZE 0x1D8U
#define RAM_START         0x20000000U
#define RAM_END           0x20008000U
#define HASH_BUFFER_SIZE  256U

static struct flash_area const s_app_area = { .fa_off = FLASH_APP_BASE, .fa_size = FLASH_APP_SIZE };
/* 只在 Boot 主循环中使用，放静态区以控制栈深。 */
static uint8_t s_hash_buffer[HASH_BUFFER_SIZE];

int flash_area_read(struct flash_area const * p_area, uint32_t offset, void * p_data, uint32_t length)
{
    if ((offset > p_area->fa_size) || (length > (p_area->fa_size - offset)))
    {
        return -1;
    }
    return flash_read(p_area->fa_off + offset, p_data, length) ? 0 : -1;
}

/** 替代 bootutil_misc.c 的实现：单槽且不写状态尾，整个分区都可放镜像。 */
uint32_t bootutil_max_image_size(struct boot_loader_state * p_state, struct flash_area const * p_area)
{
    (void)p_state;
    return flash_area_get_size(p_area);
}

/**
 * 替代 bootutil_misc.c 的同名函数：逐字节累积差异，并在返回前确认循环完整执行，
 * 使跳过循环的单次故障不能得到“相等”。
 */
fih_ret boot_fih_memequal(void const * p_left, void const * p_right, size_t length)
{
    uint8_t const * p_a = p_left;
    uint8_t const * p_b = p_right;
    volatile size_t index;
    volatile uint8_t difference = 0U;
    FIH_DECLARE(result, FIH_FAILURE);

    for (index = 0U; index < length; ++index)
    {
        difference |= (uint8_t)(p_a[index] ^ p_b[index]);
    }
    if (index == length)
    {
        result = fih_ret_encode_zero_equality(difference);
    }
    FIH_RET(result);
}

static bool header_acceptable(struct image_header const * p_header)
{
    /* 不支持加密、压缩和 RAM 装载，因此任何标志都拒绝。 */
    return (p_header->ih_magic == IMAGE_MAGIC) && (p_header->ih_flags == 0U)
           && (p_header->ih_hdr_size == APP_HEADER_SIZE) && (p_header->ih_img_size >= VECTOR_TABLE_SIZE)
           && (p_header->ih_img_size <= (FLASH_APP_SIZE - APP_HEADER_SIZE));
}

/** 签名只证明来源。链接地址错误的已签名镜像同样不能启动。 */
static bool vectors_acceptable(struct image_header const * p_header)
{
    uint32_t vectors[VECTOR_HEAD_WORDS];
    uint32_t const code_start = FLASH_APP_BASE + APP_HEADER_SIZE;

    if (flash_area_read(&s_app_area, APP_HEADER_SIZE, vectors, sizeof(vectors)) != 0)
    {
        return false;
    }
    uint32_t const stack = vectors[0];
    uint32_t const entry = vectors[1];
    return (stack > RAM_START) && (stack <= RAM_END) && ((stack % 8U) == 0U) && ((entry & 1U) == 1U)
           && (entry >= (code_start + VECTOR_TABLE_SIZE)) && (entry < (code_start + p_header->ih_img_size));
}

bool image_verify(image_version_t * p_version)
{
    struct image_header header;
    FIH_DECLARE(result, FIH_FAILURE);

    if ((flash_area_read(&s_app_area, 0U, &header, sizeof(header)) != 0) || !header_acceptable(&header))
    {
        return false;
    }
    FIH_CALL(bootutil_img_validate, result, NULL, &header, &s_app_area, s_hash_buffer, sizeof(s_hash_buffer), NULL, 0,
             NULL);
    if (FIH_NOT_EQ(result, FIH_SUCCESS) || !vectors_acceptable(&header))
    {
        return false;
    }

    *p_version = (image_version_t){
        .major = header.ih_ver.iv_major,
        .minor = header.ih_ver.iv_minor,
        .revision = header.ih_ver.iv_revision,
        .build = header.ih_ver.iv_build_num,
    };
    return true;
}
