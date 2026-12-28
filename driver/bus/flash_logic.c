#include "flash_logic.h"

#include <stddef.h>

bool flash_logic_read_valid(uint32_t address, uint32_t length)
{
    if ((address < FLASH_APP_BASE) || (address >= FLASH_END))
    {
        return false;
    }

    return length <= (FLASH_END - address);
}

bool flash_logic_erase_page_index(uint32_t address, uint32_t * p_page)
{
    if ((p_page == NULL) || (address < FLASH_APP_BASE) || (address >= FLASH_END))
    {
        return false;
    }

    uint32_t const offset = address - FLASH_BOOT_BASE;
    if ((offset % FLASH_PAGE_SIZE) != 0U)
    {
        return false;
    }

    *p_page = offset / FLASH_PAGE_SIZE;
    return true;
}

bool flash_logic_program_valid(uint32_t address, uint32_t length)
{
    if ((length == 0U) || ((length % FLASH_PROGRAM_UNIT) != 0U))
    {
        return false;
    }
    if ((address < FLASH_APP_BASE) || (address >= FLASH_END))
    {
        return false;
    }
    if ((address % FLASH_PROGRAM_UNIT) != 0U)
    {
        return false;
    }

    return length <= (FLASH_END - address);
}
