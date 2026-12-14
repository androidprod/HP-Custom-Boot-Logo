// SPDX-License-Identifier: MIT
/*
 * hp_custom_logo_wmi.c - Minimal Linux misc device bridge for HP BIOS WMI
 * (GUID 5FB7F034-2C63-45e9-BE91-3D44E2C707E4).
 *
 * Exposes /dev/hp-custom-logo (mode 0600, root-only) for hp-custom-boot-logo.
 *
 * Framing protocol on a single open file descriptor:
 *   write(): [u32 method_id][u32 bios_args_len][bios_args bytes...]
 *   read():  raw ACPI_TYPE_BUFFER returned by wmi_evaluate_method()
 */

#include <linux/acpi.h>
#include <linux/fs.h>
#include <linux/init.h>
#include <linux/miscdevice.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/slab.h>
#include <linux/uaccess.h>
#include <linux/wmi.h>

#define HPWMI_BIOS_GUID "5FB7F034-2C63-45e9-BE91-3D44E2C707E4"
#define HP_LOGO_MAX_IN_BYTES 8192
#define HP_LOGO_MAX_OUT_BYTES 8192

struct hp_logo_session {
	struct mutex lock;
	u8 *resp_buf;
	size_t resp_len;
	size_t resp_pos;
};

static int hp_logo_open(struct inode *inode, struct file *file)
{
	struct hp_logo_session *sess;

	if (!capable(CAP_SYS_ADMIN))
		return -EPERM;

	sess = kzalloc(sizeof(*sess), GFP_KERNEL);
	if (!sess)
		return -ENOMEM;

	mutex_init(&sess->lock);
	file->private_data = sess;
	return 0;
}

static int hp_logo_release(struct inode *inode, struct file *file)
{
	struct hp_logo_session *sess = file->private_data;

	if (sess) {
		kfree_sensitive(sess->resp_buf);
		kfree(sess);
	}
	return 0;
}

static ssize_t hp_logo_write(struct file *file, const char __user *ubuf,
			     size_t count, loff_t *ppos)
{
	struct hp_logo_session *sess = file->private_data;
	u8 *kbuf = NULL;
	u32 method_id, args_len;
	struct acpi_buffer input;
	struct acpi_buffer output = { ACPI_ALLOCATE_BUFFER, NULL };
	union acpi_object *obj;
	acpi_status status;
	ssize_t ret;

	if (count < 8 || count > 8 + HP_LOGO_MAX_IN_BYTES)
		return -EINVAL;

	kbuf = memdup_user(ubuf, count);
	if (IS_ERR(kbuf))
		return PTR_ERR(kbuf);

	memcpy(&method_id, kbuf, sizeof(u32));
	memcpy(&args_len, kbuf + 4, sizeof(u32));

	if (method_id < 1 || method_id > 5 || (size_t)args_len != count - 8) {
		ret = -EINVAL;
		goto out_free_in;
	}

	input.length = args_len;
	input.pointer = kbuf + 8;

	mutex_lock(&sess->lock);

	kfree_sensitive(sess->resp_buf);
	sess->resp_buf = NULL;
	sess->resp_len = 0;
	sess->resp_pos = 0;

	status = wmi_evaluate_method(HPWMI_BIOS_GUID, 0, method_id, &input, &output);
	if (ACPI_FAILURE(status)) {
		ret = -EIO;
		goto out_unlock;
	}

	obj = output.pointer;
	if (!obj || obj->type != ACPI_TYPE_BUFFER) {
		ret = -EPROTO;
		goto out_free_acpi;
	}

	if (obj->buffer.length > HP_LOGO_MAX_OUT_BYTES) {
		ret = -EMSGSIZE;
		goto out_free_acpi;
	}

	sess->resp_buf = kmemdup(obj->buffer.pointer, obj->buffer.length, GFP_KERNEL);
	if (!sess->resp_buf) {
		ret = -ENOMEM;
		goto out_free_acpi;
	}
	sess->resp_len = obj->buffer.length;
	sess->resp_pos = 0;
	ret = (ssize_t)count;

out_free_acpi:
	kfree(output.pointer);
out_unlock:
	mutex_unlock(&sess->lock);
out_free_in:
	kfree_sensitive(kbuf);
	return ret;
}

static ssize_t hp_logo_read(struct file *file, char __user *ubuf,
			    size_t count, loff_t *ppos)
{
	struct hp_logo_session *sess = file->private_data;
	ssize_t avail, to_copy;

	mutex_lock(&sess->lock);
	if (!sess->resp_buf || sess->resp_pos >= sess->resp_len) {
		mutex_unlock(&sess->lock);
		return 0;
	}

	avail = sess->resp_len - sess->resp_pos;
	to_copy = min_t(ssize_t, count, avail);

	if (copy_to_user(ubuf, sess->resp_buf + sess->resp_pos, to_copy)) {
		mutex_unlock(&sess->lock);
		return -EFAULT;
	}
	sess->resp_pos += to_copy;
	mutex_unlock(&sess->lock);
	return to_copy;
}

static const struct file_operations hp_logo_fops = {
	.owner = THIS_MODULE,
	.open = hp_logo_open,
	.release = hp_logo_release,
	.write = hp_logo_write,
	.read = hp_logo_read,
};

static struct miscdevice hp_logo_miscdev = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "hp-custom-logo",
	.fops = &hp_logo_fops,
	.mode = 0600,
};

static int __init hp_logo_init(void)
{
	if (!wmi_has_guid(HPWMI_BIOS_GUID)) {
		pr_err("hp_custom_logo_wmi: HP BIOS WMI GUID %s not present\n",
		       HPWMI_BIOS_GUID);
		return -ENODEV;
	}
	return misc_register(&hp_logo_miscdev);
}

static void __exit hp_logo_exit(void)
{
	misc_deregister(&hp_logo_miscdev);
}

module_init(hp_logo_init);
module_exit(hp_logo_exit);

MODULE_LICENSE("Dual MIT/GPL");
MODULE_AUTHOR("hp-custom-boot-logo contributors");
MODULE_DESCRIPTION("HP BIOS WMI bridge for hp-custom-boot-logo");
