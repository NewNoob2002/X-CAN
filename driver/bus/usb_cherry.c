/*
 * interface/usb_if.h 的实现：CherryUSB fsdev 之上的适配层。
 *
 * 上游缺陷在这里处理，不改 vendor 文件：
 *  - 挂起、唤醒、取消配置不产生事件 → 每次中断后按寄存器和配置值重新计算可用状态。
 *  - 中断中继续读写已作废的缓冲 → 端点只使用本层的中转缓冲。
 *  - STALL、清除 STALL、查询 STALL、部分标准请求有误 → 用链接器 --wrap 替换。
 */
#include "usb_cherry.h"

#include <stdatomic.h>
#include <stddef.h>
#include <string.h>

#include "startup.h"
#include "stm32g431xx.h"
#include "usbd_core.h"

#include "usb_desc_profile.h"
#include "usb_setup_filter.h"

#define BUS_ID 0U

#define HALT_IN  1U
#define HALT_OUT 2U

/* tSTARTUP 最大 1 µs；最高 150 MHz 时 200 次循环必然超过它。 */
#define STARTUP_DELAY_LOOPS 200U

_Static_assert((USB_CHERRY_IRQ_PRIORITY >= 5U) && (USB_CHERRY_IRQ_PRIORITY < 15U),
               "USB ISR must be allowed to call FromISR APIs and preempt the kernel");
_Static_assert(USB_BULK_TRANSFER_MAX % USB_DESC_BULK_MPS == 0U, "bounce buffer size");

static usb_callbacks_t const * s_p_callbacks;

/* 以下状态由 USB 中断与 usb_lock() 临界区共同保护。 */
static bool s_ready;
static bool s_rx_active;
static bool s_tx_active;
static uint8_t s_halted;
static uint8_t * s_p_rx_user;
/* 按字对齐；奇数长度发送时上游会多读一个字节，缓冲长度为偶数即可容纳。 */
static _Alignas(4) uint8_t s_rx_buffer[USB_BULK_TRANSFER_MAX];
static _Alignas(4) uint8_t s_tx_buffer[USB_BULK_TRANSFER_MAX];

/* EP0 OUT 数据阶段尚可接收的字节数。 */
static uint32_t s_ep0_out_remaining;
/* 等待 EP0 空闲的上限。144 MHz 下不少于 20 ms，只在主机中途放弃传输时用尽。 */
#define QUIESCE_POLLS 150000U
/* 最近一次已接受的 OUT 厂商请求是否仍在等待 EP0 IN 状态阶段（ZLP）被主机确认。 */
static atomic_bool s_ep0_in_status_pending;
/* 当前控制传输尚未走完状态阶段。 */
static atomic_bool s_ep0_active;
static bool s_ep0_host_to_device;

int __real_usbd_ep_set_stall(uint8_t busid, uint8_t const ep);
void __real_usbd_event_ep0_setup_complete_handler(uint8_t busid, uint8_t * p_setup);
void __real_usbd_event_ep_out_complete_handler(uint8_t busid, uint8_t ep, uint32_t nbytes);
int __wrap_usbd_ep_set_stall(uint8_t busid, uint8_t const ep);
int __wrap_usbd_ep_clear_stall(uint8_t busid, uint8_t const ep);
int __wrap_usbd_ep_is_stalled(uint8_t busid, uint8_t const ep, uint8_t * p_stalled);
void __wrap_usbd_event_ep0_setup_complete_handler(uint8_t busid, uint8_t * p_setup);
void __wrap_usbd_event_ep_out_complete_handler(uint8_t busid, uint8_t ep, uint32_t nbytes);
void usb_dc_low_level_init(void);
void USB_LP_IRQHandler(void);

/**
 * @brief 屏蔽 USB 及更低优先级中断（含 PendSV），不影响优先级更高的 FDCAN。
 *        只升高屏蔽级别，因此可嵌套在 RTOS 临界区内。
 * @return 原 BASEPRI。
 */
static uint32_t usb_lock(void)
{
    uint32_t const previous = __get_BASEPRI();

    __set_BASEPRI_MAX(USB_CHERRY_IRQ_PRIORITY << (8U - __NVIC_PRIO_BITS));
    __ISB();
    return previous;
}

static void usb_unlock(uint32_t previous)
{
    __set_BASEPRI(previous);
}

static volatile uint16_t * ep_register(uint32_t index)
{
    /* EPnR 按 4 字节间隔排列。 */
    return &USB->EP0R + (index * 2U);
}

/**
 * @brief 改写端点寄存器的状态域。STAT 与 DTOG 写 1 翻转，CTR 写 0 清除。
 * @param index 端点号。
 * @param stat_mask USB_EPRX_STAT 或 USB_EPTX_STAT。
 * @param status 目标状态位。
 * @param clear 需要清零的 DTOG 位和 CTR 位。
 */
static void ep_modify(uint32_t index, uint16_t stat_mask, uint16_t status, uint16_t clear)
{
    volatile uint16_t * const p_reg = ep_register(index);
    uint16_t const current = *p_reg;
    uint16_t value = current & USB_EPREG_MASK;

    value |= USB_EP_CTR_RX | USB_EP_CTR_TX;
    value &= (uint16_t)~(clear & (USB_EP_CTR_RX | USB_EP_CTR_TX));
    value |= (uint16_t)(current & clear & (USB_EP_DTOG_RX | USB_EP_DTOG_TX));
    value |= (uint16_t)((current & stat_mask) ^ status);
    *p_reg = value;
}

/** @brief 作废两个批量端点上的传输，丢弃待处理的完成标志。 */
static void abort_transfers(void)
{
    usb_desc_profile_t const * const p_profile = usb_desc_profile();
    if (!p_profile->has_bulk_endpoints)
    {
        return;
    }

    /* 仅挂起时保持 NAK 与数据翻转位；取消配置后端点不再应答。 */
    bool const configured = usb_device_is_configured(BUS_ID);
    uint16_t rx_status = configured ? USB_EP_RX_NAK : USB_EP_RX_DIS;
    uint16_t tx_status = configured ? USB_EP_TX_NAK : USB_EP_TX_DIS;

    if (configured && ((s_halted & HALT_OUT) != 0U))
    {
        rx_status = USB_EP_RX_STALL;
    }
    if (configured && ((s_halted & HALT_IN) != 0U))
    {
        tx_status = USB_EP_TX_STALL;
    }

    ep_modify((uint32_t)(p_profile->ep_out & 0x7FU), USB_EPRX_STAT, rx_status, USB_EP_CTR_RX);
    ep_modify((uint32_t)(p_profile->ep_in & 0x7FU), USB_EPTX_STAT, tx_status, USB_EP_CTR_TX);
    s_rx_active = false;
    s_tx_active = false;
}

static void set_not_ready(void)
{
    abort_transfers();
    atomic_store(&s_ep0_in_status_pending, false);
    atomic_store(&s_ep0_active, false);
    if (s_ready)
    {
        s_ready = false;
        s_p_callbacks->on_ready(false);
    }
}

static void update_ready(void)
{
    /* 无 VBUS 检测，拔线表现为挂起。上游以 FSUSP 记录挂起，唤醒时清除。 */
    bool const ready = usb_device_is_configured(BUS_ID) && ((USB->CNTR & USB_CNTR_FSUSP) == 0U);

    if (!ready && s_ready)
    {
        set_not_ready();
    }
    else if (ready && !s_ready)
    {
        s_ready = true;
        s_p_callbacks->on_ready(true);
    }
}

static void usb_event(uint8_t busid, uint8_t event)
{
    (void)busid;

    /* 总线复位与重新 SET_CONFIGURATION 都会丢弃在途传输并解除端点 halt。 */
    if ((event == USBD_EVENT_RESET) || (event == USBD_EVENT_CONFIGURED))
    {
        s_halted = 0U;
        set_not_ready();
    }
}

static void bulk_out_complete(uint8_t busid, uint8_t ep, uint32_t nbytes)
{
    (void)busid;
    (void)ep;

    if (s_rx_active && (nbytes <= sizeof(s_rx_buffer)))
    {
        s_rx_active = false;
        (void)memcpy(s_p_rx_user, s_rx_buffer, nbytes);
        s_p_callbacks->on_bulk_received(nbytes);
    }
}

static void bulk_in_complete(uint8_t busid, uint8_t ep, uint32_t nbytes)
{
    (void)busid;
    (void)ep;
    (void)nbytes;

    if (s_tx_active)
    {
        s_tx_active = false;
        s_p_callbacks->on_bulk_sent();
    }
}

int __wrap_usbd_ep_set_stall(uint8_t busid, uint8_t const ep)
{
    usb_desc_profile_t const * const p_profile = usb_desc_profile();

    if (ep == USB_CONTROL_IN_EP0)
    {
        /* 上游只 STALL IN；带 OUT 数据的请求会一直 NAK 到主机超时。 */
        (void)__real_usbd_ep_set_stall(busid, USB_CONTROL_OUT_EP0);
        atomic_store(&s_ep0_active, false);
    }
    else if (p_profile->has_bulk_endpoints && (ep == p_profile->ep_in))
    {
        s_halted |= HALT_IN;
    }
    else if (p_profile->has_bulk_endpoints && (ep == p_profile->ep_out))
    {
        s_halted |= HALT_OUT;
    }
    else
    {
        return -1;
    }

    return __real_usbd_ep_set_stall(busid, ep);
}

/*
 * 上游清除 halt 时无条件把 OUT 置为 VALID（即使没有接收缓冲），
 * 并把 IN 置为 NAK（丢掉已装载的包，发送永不完成）。
 */
int __wrap_usbd_ep_clear_stall(uint8_t busid, uint8_t const ep)
{
    (void)busid;

    usb_desc_profile_t const * const p_profile = usb_desc_profile();
    if (p_profile->has_bulk_endpoints && (ep == p_profile->ep_in))
    {
        uint32_t const index = (uint32_t)(p_profile->ep_in & 0x7FU);
        s_halted &= (uint8_t)~HALT_IN;
        bool const resume = s_tx_active && ((*ep_register(index) & USB_EP_CTR_TX) == 0U);
        ep_modify(index, USB_EPTX_STAT, resume ? USB_EP_TX_VALID : USB_EP_TX_NAK,
                  USB_EP_DTOG_TX);
    }
    else if (p_profile->has_bulk_endpoints && (ep == p_profile->ep_out))
    {
        uint32_t const index = (uint32_t)(p_profile->ep_out & 0x7FU);
        s_halted &= (uint8_t)~HALT_OUT;
        bool const resume = s_rx_active && ((*ep_register(index) & USB_EP_CTR_RX) == 0U);
        ep_modify(index, USB_EPRX_STAT, resume ? USB_EP_RX_VALID : USB_EP_RX_NAK,
                  USB_EP_DTOG_RX);
    }
    else
    {
        return -1;
    }

    return 0;
}

/* 上游按位与判断 STALL，会把 VALID（两位全 1）也报告为 STALL。 */
int __wrap_usbd_ep_is_stalled(uint8_t busid, uint8_t const ep, uint8_t * p_stalled)
{
    (void)busid;

    uint16_t const value = *ep_register(ep & 0x7U);
    *p_stalled = ((ep & 0x80U) != 0U) ? ((value & USB_EPTX_STAT) == USB_EP_TX_STALL)
                                      : ((value & USB_EPRX_STAT) == USB_EP_RX_STALL);
    return 0;
}

void __wrap_usbd_event_ep0_setup_complete_handler(uint8_t busid, uint8_t * p_setup)
{
    atomic_store(&s_ep0_active, true);
    s_ep0_host_to_device = (p_setup[0] & 0x80U) == 0U;
    s_ep0_out_remaining = 0U;
    if (!usb_setup_allowed(p_setup))
    {
        (void)__wrap_usbd_ep_set_stall(busid, USB_CONTROL_IN_EP0);
        return;
    }
    if (s_ep0_host_to_device)
    {
        s_ep0_out_remaining = (uint32_t)p_setup[6] | ((uint32_t)p_setup[7] << 8);
    }

    __real_usbd_event_ep0_setup_complete_handler(busid, p_setup);
}

/* 主机超发时上游的剩余长度下溢并持续向后写 EP0 缓冲。 */
void __wrap_usbd_event_ep_out_complete_handler(uint8_t busid, uint8_t ep, uint32_t nbytes)
{
    if (ep == USB_CONTROL_OUT_EP0)
    {
        if (nbytes > s_ep0_out_remaining)
        {
            (void)__wrap_usbd_ep_set_stall(busid, USB_CONTROL_IN_EP0);
            return;
        }
        s_ep0_out_remaining -= nbytes;
        if (nbytes == 0U)
        {
            /* IN 请求的状态阶段。 */
            atomic_store(&s_ep0_active, false);
        }
    }

    __real_usbd_event_ep_out_complete_handler(busid, ep, nbytes);
}

/*
 * 所有厂商请求都经由这里。MS OS 2.0 不注册给核心：核心只按 bRequest 匹配其
 * vendor code，会吞掉收件人为接口的同号请求。
 */
static int vendor_request(uint8_t busid, struct usb_setup_packet * p_setup, uint8_t ** pp_data,
                          uint32_t * p_length)
{
    (void)busid;

    usb_desc_profile_t const * const p_profile = usb_desc_profile();
    uint8_t const recipient = p_setup->bmRequestType & USB_REQUEST_RECIPIENT_MASK;
    bool const device_to_host = (p_setup->bmRequestType & USB_REQUEST_DIR_MASK) != 0U;

    if (recipient == USB_REQUEST_RECIPIENT_DEVICE)
    {
        if (!device_to_host || (p_setup->bRequest != USB_DESC_MSOS_VENDOR_CODE)
            || (p_setup->wIndex != USB_DESC_MSOS_INDEX))
        {
            return -1;
        }
        /* 核心只读取该指针指向的内容（复制到 EP0 缓冲）。 */
        *pp_data = (uint8_t *)(uintptr_t)p_profile->p_msos;
        *p_length = p_profile->msos_size;
        return 0;
    }

    if ((recipient != USB_REQUEST_RECIPIENT_INTERFACE)
        || ((p_setup->wIndex & 0xFFU) >= p_profile->interface_count))
    {
        return -1;
    }

    usb_control_request_t const request = {
        .interface_number = (uint8_t)(p_setup->wIndex & 0xFFU),
        .request = p_setup->bRequest,
        .value = p_setup->wValue,
        .length = p_setup->wLength,
        .device_to_host = device_to_host,
    };
    uint32_t produced = 0U;

    if (!s_p_callbacks->on_control(&request, *pp_data, &produced))
    {
        return -1;
    }
    if (!device_to_host)
    {
        /* 返回后上游会立即在 EP0 IN 挂起 ZLP 状态阶段，待主机取走后在 ISR 清零。 */
        atomic_store(&s_ep0_in_status_pending, true);
        *p_length = 0U;
        return 0;
    }

    if (produced > USB_CONTROL_DATA_MAX)
    {
        produced = USB_CONTROL_DATA_MAX;
    }
    if (produced > request.length)
    {
        produced = request.length;
    }
    /* 上游对“要求数据却返回 0 字节”会发两个 ZLP 并卡住状态阶段，改为 STALL。 */
    if ((produced == 0U) && (request.length != 0U))
    {
        return -1;
    }
    *p_length = produced;
    return 0;
}

static uint8_t const * device_descriptor(uint8_t speed)
{
    (void)speed;
    return usb_desc_profile()->p_device;
}

static uint8_t const * config_descriptor(uint8_t speed)
{
    (void)speed;
    return usb_desc_profile()->p_config;
}

static char const * string_descriptor(uint8_t speed, uint8_t index)
{
    (void)speed;
    return usb_desc_string(index);
}

/**
 * @brief 覆盖上游弱定义，在 usb_dc_init() 写寄存器之前完成时钟、引脚和模拟部分上电。
 */
void usb_dc_low_level_init(void)
{
    /* RM0440 §7.4.26：CLK48SEL=10 选 PLLQ。 */
    RCC->CCIPR = (RCC->CCIPR & ~RCC_CCIPR_CLK48SEL) | RCC_CCIPR_CLK48SEL_1;

    /* PA11/PA12 的 USB 是附加功能：保持模拟模式、无上下拉，使能外设后自动接管。 */
    RCC->AHB2ENR |= RCC_AHB2ENR_GPIOAEN;
    (void)RCC->AHB2ENR;
    GPIOA->PUPDR &= ~(GPIO_PUPDR_PUPD11 | GPIO_PUPDR_PUPD12);
    GPIOA->MODER |= GPIO_MODER_MODE11 | GPIO_MODER_MODE12;

    RCC->APB1ENR1 |= RCC_APB1ENR1_USBEN;
    (void)RCC->APB1ENR1;
    RCC->APB1RSTR1 |= RCC_APB1RSTR1_USBRST;
    RCC->APB1RSTR1 &= ~RCC_APB1RSTR1_USBRST;

    /* RM0440 §45.5.2：先清 PDWN 并等待 tSTARTUP，之后才能释放 FRES；上游没有等待。 */
    USB->CNTR = USB_CNTR_FRES;
    for (uint32_t count = 0U; count < STARTUP_DELAY_LOOPS; ++count)
    {
        __NOP();
    }

    NVIC_SetPriority(USB_LP_IRQn, USB_CHERRY_IRQ_PRIORITY);
    NVIC_ClearPendingIRQ(USB_LP_IRQn);
}

void USB_LP_IRQHandler(void)
{
    uint16_t const address = USB->DADDR;

    USBD_IRQHandler(BUS_ID);

    /* 上游挂起处理用 FRES 复位宏单元且只恢复 EPnR；若地址因此丢失则补回。 */
    if (((USB->CNTR & USB_CNTR_FSUSP) != 0U) && (USB->DADDR == 0U))
    {
        USB->DADDR = address;
    }
    update_ready();
    if (atomic_load(&s_ep0_in_status_pending)
        && ((USB->EP0R & USB_EPTX_STAT) != USB_EP_TX_VALID))
    {
        atomic_store(&s_ep0_in_status_pending, false);
    }
    if (s_ep0_host_to_device && (s_ep0_out_remaining == 0U)
        && ((USB->EP0R & USB_EPTX_STAT) != USB_EP_TX_VALID))
    {
        /* OUT 请求的状态阶段。 */
        atomic_store(&s_ep0_active, false);
    }
}

void usb_cherry_quiesce(void)
{
    for (uint32_t count = QUIESCE_POLLS;; --count)
    {
        NVIC_DisableIRQ(USB_LP_IRQn);
        __DSB();
        __ISB();
        if ((count == 0U) || (!atomic_load(&s_ep0_active) && ((USB->ISTR & USB_ISTR_CTR) == 0U)))
        {
            return;
        }
        NVIC_EnableIRQ(USB_LP_IRQn);
        __ISB();
    }
}

void usb_cherry_resume(void)
{
    NVIC_EnableIRQ(USB_LP_IRQn);
}

bool usb_cherry_ep0_status_pending(void)
{
    return atomic_load(&s_ep0_in_status_pending);
}

void usb_cherry_disconnect(void)
{
    NVIC_DisableIRQ(USB_LP_IRQn);
    /* RM0440 §45.6.6：清除内部 D+ 上拉，使主机识别 SE0 断开。 */
    USB->BCDR &= (uint16_t)~USB_BCDR_DPPU;
    __DSB();
}

static bool usb_clock_ready(void)
{
    uint32_t const ready = RCC_CR_HSERDY | RCC_CR_PLLRDY;

    return ((RCC->CR & ready) == ready)
           && ((RCC->PLLCFGR & RCC_PLLCFGR_PLLSRC) == RCC_PLLCFGR_PLLSRC_HSE)
           && ((RCC->PLLCFGR & RCC_PLLCFGR_PLLQEN) != 0U);
}

bool usb_init(usb_callbacks_t const * p_callbacks)
{
    static struct usb_bos_descriptor bos;
    static struct usb_descriptor const descriptor = {
        .device_descriptor_callback = device_descriptor,
        .config_descriptor_callback = config_descriptor,
        .string_descriptor_callback = string_descriptor,
        .bos_descriptor = &bos,
    };
    /* 只登记一个核心接口：它仅用于接收厂商请求，多登记会使 on_control 被重试。 */
    static struct usbd_interface vendor_interface = { .vendor_handler = vendor_request };
    static struct usbd_endpoint out_endpoint = { .ep_cb = bulk_out_complete };
    static struct usbd_endpoint in_endpoint = { .ep_cb = bulk_in_complete };

    usb_desc_profile_t const * const p_profile = usb_desc_profile();

    if ((p_profile == NULL) || (s_p_callbacks != NULL) || (p_callbacks == NULL)
        || (p_callbacks->on_control == NULL) || (p_callbacks->on_ready == NULL)
        || (p_profile->has_bulk_endpoints
            && ((p_callbacks->on_bulk_received == NULL) || (p_callbacks->on_bulk_sent == NULL)))
        || !usb_clock_ready())
    {
        return false;
    }
    s_p_callbacks = p_callbacks;
    atomic_store(&s_ep0_in_status_pending, false);

    bos.string = p_profile->p_bos;
    bos.string_len = p_profile->bos_size;

    uint32_t const * const p_uid = (uint32_t const *)UID_BASE;
    uint32_t const uid[3] = { p_uid[0], p_uid[1], p_uid[2] };
    usb_desc_set_serial(uid);

    usbd_desc_register(BUS_ID, &descriptor);
    usbd_add_interface(BUS_ID, &vendor_interface);
    if (p_profile->has_bulk_endpoints)
    {
        out_endpoint.ep_addr = p_profile->ep_out;
        in_endpoint.ep_addr = p_profile->ep_in;
        usbd_add_endpoint(BUS_ID, &out_endpoint);
        usbd_add_endpoint(BUS_ID, &in_endpoint);
    }
    if (usbd_initialize(BUS_ID, USB_BASE, usb_event) != 0)
    {
        return false;
    }
    NVIC_EnableIRQ(USB_LP_IRQn);
    return true;
}

bool usb_bulk_receive(uint8_t * p_data, uint32_t capacity)
{
    usb_desc_profile_t const * const p_profile = usb_desc_profile();
    if (!p_profile->has_bulk_endpoints || (p_data == NULL) || (capacity == 0U)
        || (capacity > USB_BULK_TRANSFER_MAX) || ((capacity % USB_DESC_BULK_MPS) != 0U))
    {
        return false;
    }

    uint32_t const lock = usb_lock();
    bool const started = s_ready && !s_rx_active
                         && (usbd_ep_start_read(BUS_ID, p_profile->ep_out, s_rx_buffer, capacity) == 0);
    if (started)
    {
        s_p_rx_user = p_data;
        s_rx_active = true;
        /* 上游启动传输会覆盖 halt，须恢复；清除 halt 时再继续。 */
        if ((s_halted & HALT_OUT) != 0U)
        {
            ep_modify((uint32_t)(p_profile->ep_out & 0x7FU), USB_EPRX_STAT, USB_EP_RX_STALL, 0U);
        }
    }
    usb_unlock(lock);
    return started;
}

bool usb_bulk_send(uint8_t const * p_data, uint32_t length)
{
    usb_desc_profile_t const * const p_profile = usb_desc_profile();
    if (!p_profile->has_bulk_endpoints || (p_data == NULL) || (length == 0U)
        || (length > USB_BULK_TRANSFER_MAX) || ((length % USB_DESC_BULK_MPS) == 0U))
    {
        return false;
    }

    uint32_t const lock = usb_lock();
    bool started = s_ready && !s_tx_active;
    if (started)
    {
        (void)memcpy(s_tx_buffer, p_data, length);
        started = usbd_ep_start_write(BUS_ID, p_profile->ep_in, s_tx_buffer, length) == 0;
    }
    if (started)
    {
        s_tx_active = true;
        if ((s_halted & HALT_IN) != 0U)
        {
            ep_modify((uint32_t)(p_profile->ep_in & 0x7FU), USB_EPTX_STAT, USB_EP_TX_STALL, 0U);
        }
    }
    usb_unlock(lock);
    return started;
}
