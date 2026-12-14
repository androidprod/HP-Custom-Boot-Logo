#include <linux/module.h>
#include <linux/export-internal.h>
#include <linux/compiler.h>

MODULE_INFO(name, KBUILD_MODNAME);

__visible struct module __this_module
__section(".gnu.linkonce.this_module") = {
	.name = KBUILD_MODNAME,
	.init = init_module,
#ifdef CONFIG_MODULE_UNLOAD
	.exit = cleanup_module,
#endif
	.arch = MODULE_ARCH_INIT,
};



static const struct modversion_info ____versions[]
__used __section("__versions") = {
	{ 0xf8faa012, "kfree_sensitive" },
	{ 0xcb8b6ec6, "kfree" },
	{ 0xbd03ed67, "__ref_stack_chk_guard" },
	{ 0x334e7b26, "memdup_user" },
	{ 0x9aa6980d, "mutex_lock" },
	{ 0xb1aae510, "wmi_evaluate_method" },
	{ 0x386e4ba3, "kmemdup_noprof" },
	{ 0x9aa6980d, "mutex_unlock" },
	{ 0xd272d446, "__stack_chk_fail" },
	{ 0x5cb46e6d, "validate_usercopy_range" },
	{ 0xa61fd7aa, "__check_object_size" },
	{ 0x092a35a2, "_copy_to_user" },
	{ 0x14944d3c, "misc_deregister" },
	{ 0x0c161ddc, "capable" },
	{ 0xbd03ed67, "random_kmalloc_seed" },
	{ 0x88f79fc5, "kmalloc_caches" },
	{ 0x58fe484a, "__kmalloc_cache_noprof" },
	{ 0x9aa6980d, "mutex_init_generic" },
	{ 0xd272d446, "__fentry__" },
	{ 0xe6112ad6, "wmi_has_guid" },
	{ 0x0a885753, "misc_register" },
	{ 0xd272d446, "__x86_return_thunk" },
	{ 0xe8213e80, "_printk" },
	{ 0x64cdbc79, "module_layout" },
};

static const u32 ____version_ext_crcs[]
__used __section("__version_ext_crcs") = {
	0xf8faa012,
	0xcb8b6ec6,
	0xbd03ed67,
	0x334e7b26,
	0x9aa6980d,
	0xb1aae510,
	0x386e4ba3,
	0x9aa6980d,
	0xd272d446,
	0x5cb46e6d,
	0xa61fd7aa,
	0x092a35a2,
	0x14944d3c,
	0x0c161ddc,
	0xbd03ed67,
	0x88f79fc5,
	0x58fe484a,
	0x9aa6980d,
	0xd272d446,
	0xe6112ad6,
	0x0a885753,
	0xd272d446,
	0xe8213e80,
	0x64cdbc79,
};
static const char ____version_ext_names[]
__used __section("__version_ext_names") =
	"kfree_sensitive\0"
	"kfree\0"
	"__ref_stack_chk_guard\0"
	"memdup_user\0"
	"mutex_lock\0"
	"wmi_evaluate_method\0"
	"kmemdup_noprof\0"
	"mutex_unlock\0"
	"__stack_chk_fail\0"
	"validate_usercopy_range\0"
	"__check_object_size\0"
	"_copy_to_user\0"
	"misc_deregister\0"
	"capable\0"
	"random_kmalloc_seed\0"
	"kmalloc_caches\0"
	"__kmalloc_cache_noprof\0"
	"mutex_init_generic\0"
	"__fentry__\0"
	"wmi_has_guid\0"
	"misc_register\0"
	"__x86_return_thunk\0"
	"_printk\0"
	"module_layout\0"
;

MODULE_INFO(depends, "wmi");


MODULE_INFO(srcversion, "6289B582C951E953B9460F4");
