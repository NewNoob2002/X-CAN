MEMORY
{
    /* 仅供 App 独立开发，从硬件复位地址启动。 */
    FLASH (rx) : ORIGIN = 0x08000000, LENGTH = 78K
    RAM (rwx)  : ORIGIN = 0x20000000, LENGTH = 32K
}

INCLUDE image.ld
