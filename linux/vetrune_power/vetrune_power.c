// SPDX-License-Identifier: (GPL-2.0-only OR MIT)
/*
 * Vetrune Power event bridge. The desktop owns policy. No polling, hardware
 * writes, references to power_supply instances or user-controlled commands.
 */
#include <linux/atomic.h>
#include <linux/jiffies.h>
#include <linux/kobject.h>
#include <linux/module.h>
#include <linux/notifier.h>
#include <linux/power_supply.h>
#include <linux/suspend.h>
#include <linux/sysfs.h>
#include <linux/workqueue.h>

#define VETRUNE_BATCH_MS 250

static struct kobject *vetrune_kobj;
static bool stopping;
static atomic64_t event_seq = ATOMIC64_INIT(0);
static atomic64_t resume_count = ATOMIC64_INIT(0);

static ssize_t abi_version_show(struct kobject *kobj,
				struct kobj_attribute *attr, char *buf)
{
	return sysfs_emit(buf, "1\n");
}

static ssize_t event_seq_show(struct kobject *kobj,
			      struct kobj_attribute *attr, char *buf)
{
	if (READ_ONCE(stopping))
		return -ENODEV;

	return sysfs_emit(buf, "%lld\n", atomic64_read(&event_seq));
}

static ssize_t resume_count_show(struct kobject *kobj,
				 struct kobj_attribute *attr, char *buf)
{
	return sysfs_emit(buf, "%lld\n", atomic64_read(&resume_count));
}

static struct kobj_attribute abi_version_attr = __ATTR_RO(abi_version);
static struct kobj_attribute event_seq_attr = __ATTR_RO(event_seq);
static struct kobj_attribute resume_count_attr = __ATTR_RO(resume_count);

static struct attribute *power_attrs[] = {
	&abi_version_attr.attr,
	&event_seq_attr.attr,
	&resume_count_attr.attr,
	NULL,
};

static const struct attribute_group power_group = {
	.attrs = power_attrs,
};

static void publish_event(struct work_struct *work)
{
	atomic64_inc(&event_seq);
	sysfs_notify(vetrune_kobj, NULL, "event_seq");
}
static DECLARE_DELAYED_WORK(notify_work, publish_event);

static void queue_event(void)
{
	/* Keep the first deadline even if firmware keeps reporting changes. */
	queue_delayed_work(system_freezable_wq, &notify_work,
			   msecs_to_jiffies(VETRUNE_BATCH_MS));
}

static int supply_changed(struct notifier_block *nb, unsigned long event,
			  void *data)
{
	if (event != PSY_EVENT_PROP_CHANGED)
		return NOTIFY_DONE;

	queue_event();
	return NOTIFY_OK;
}

static int pm_changed(struct notifier_block *nb, unsigned long event, void *data)
{
	switch (event) {
	case PM_POST_SUSPEND:
	case PM_POST_HIBERNATION:
	case PM_POST_RESTORE:
		atomic64_inc(&resume_count);
		queue_event();
		return NOTIFY_OK;
	default:
		return NOTIFY_DONE;
	}
}

static struct notifier_block supply_nb = { .notifier_call = supply_changed };
static struct notifier_block pm_nb = { .notifier_call = pm_changed };

static void remove_interface(void)
{
	cancel_delayed_work_sync(&notify_work);
	/* Removing a sysfs file alone need not wake an existing poll waiter.
	 * Fail both a racing first read and a re-read after the last wakeup.
	 */
	WRITE_ONCE(stopping, true);
	sysfs_notify(vetrune_kobj, NULL, "event_seq");
	sysfs_remove_group(vetrune_kobj, &power_group);
	kobject_put(vetrune_kobj);
}

static int __init vetrune_power_init(void)
{
	int ret;

	vetrune_kobj = kobject_create_and_add("vetrune_power", kernel_kobj);
	if (!vetrune_kobj)
		return -ENOMEM;

	ret = sysfs_create_group(vetrune_kobj, &power_group);
	if (ret) {
		kobject_put(vetrune_kobj);
		return ret;
	}

	ret = power_supply_reg_notifier(&supply_nb);
	if (ret)
		goto remove;
	ret = register_pm_notifier(&pm_nb);
	if (ret) {
		power_supply_unreg_notifier(&supply_nb);
		goto remove;
	}
	return 0;

remove:
	remove_interface();
	return ret;
}

static void __exit vetrune_power_exit(void)
{
	unregister_pm_notifier(&pm_nb);
	power_supply_unreg_notifier(&supply_nb);
	remove_interface();
}

module_init(vetrune_power_init);
module_exit(vetrune_power_exit);

MODULE_LICENSE("Dual MIT/GPL");
MODULE_DESCRIPTION("Vetrune Power supply and resume event bridge");
MODULE_VERSION("0.1.0");
