#include "debounce.h"

#include <stddef.h>

bool
debounce_init (debounce_t * p_deb, bool b_initial, uint32_t threshold)
{
    bool b_ok = false;

    if ((NULL != p_deb) && (0U != threshold))
    {
        p_deb->threshold  = threshold;
        p_deb->diff_count = 0U;
        p_deb->b_stable   = b_initial;
        b_ok              = true;
    }

    return b_ok;
}

bool
debounce_update (debounce_t * p_deb, bool b_raw)
{
    bool b_changed = false;

    if ((NULL == p_deb) || (0U == p_deb->threshold))
    {
        /* 无效句柄或未初始化阈值时忽略本次采样。 */
    }
    else if (b_raw == p_deb->b_stable)
    {
        p_deb->diff_count = 0U;
    }
    else
    {
        /* diff_count 达到 threshold 即清零，不会发生 uint32_t 溢出。 */
        p_deb->diff_count++;

        if (p_deb->diff_count >= p_deb->threshold)
        {
            p_deb->b_stable   = b_raw;
            p_deb->diff_count = 0U;
            b_changed         = true;
        }
    }

    return b_changed;
}

bool
debounce_state (debounce_t const * p_deb)
{
    bool b_level = false;

    if (NULL != p_deb)
    {
        b_level = p_deb->b_stable;
    }

    return b_level;
}

/*** end of file ***/
