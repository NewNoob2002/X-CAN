#ifndef XCAN_USB_ASSERT_H
#define XCAN_USB_ASSERT_H

/*
 * 仅以 -include 注入 CherryUSB 源文件。上游的 USB_ASSERT 失败后原地死循环且没有覆盖入口，
 * 因此先展开 usb_log.h（其包含保护使后续包含无效），再改为进入安全停机。
 */
#include <stdbool.h>
#include <stdint.h>

#include "usb_config.h"
#include "usb_log.h"

#include "startup.h"

#undef USB_ASSERT
#undef USB_ASSERT_MSG
#define USB_ASSERT(condition)    \
    do                           \
    {                            \
        if (!(condition))        \
        {                        \
            platform_halt();     \
        }                        \
    } while (false)
#define USB_ASSERT_MSG(condition, ...) USB_ASSERT(condition)

#endif
