MEMORY
{
    /* 跳过 0x200 字节的镜像头，产品数据区从 0x0801F800 开始。 */
    FLASH (rx) : ORIGIN = 0x0800C200, LENGTH = 78K - 0x200
    RAM (rwx)  : ORIGIN = 0x20000000, LENGTH = 32K
}

INCLUDE image.ld
