/* 在电脑上运行 Boot 的真实验签代码：文件内容放到 App 分区起始处，其余为 0xFF。 */
#include "flash_if.h"
#include "image_if.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static uint8_t s_app[FLASH_APP_SIZE];
/* 模拟该字节所在双字有 ECC 错误。 */
static long s_ecc_offset = -1;

bool flash_read(uint32_t address, void * p_data, uint32_t length)
{
    if ((address < FLASH_APP_BASE) || (length > sizeof(s_app)) || ((address - FLASH_APP_BASE) > (sizeof(s_app) - length)))
    {
        return false;
    }
    uint32_t const offset = address - FLASH_APP_BASE;
    if ((s_ecc_offset >= (long)offset) && (s_ecc_offset < (long)(offset + length)))
    {
        return false;
    }
    memcpy(p_data, &s_app[offset], length);
    return true;
}

int main(int argc, char ** argv)
{
    image_version_t version;

    memset(s_app, 0xFF, sizeof(s_app));
    FILE * p_file = (argc >= 2) ? fopen(argv[1], "rb") : NULL;
    if (p_file == NULL)
    {
        return 2;
    }
    (void)fread(s_app, 1U, sizeof(s_app), p_file);
    (void)fclose(p_file);
    if (argc >= 3)
    {
        s_ecc_offset = strtol(argv[2], NULL, 0);
    }
    if (!image_verify(&version))
    {
        puts("rejected");
        return 0;
    }
    printf("accepted %u.%u.%u+%u %s\n", version.major, version.minor, version.revision, (unsigned)version.build,
           image_uses_development_key() ? "dev" : "release");
    return 0;
}
