/*
 * A sound card of its own for the tests of `kachel/audio` (ADR 0113, #330, run b): a SPA device that a client exports on the
 * private PipeWire with `pw_core_export`, so that the tests can see a card, its profiles and its routes without hardware.
 *
 * Profiles: 0 off (no routes), 1 analog (available), 2 headset (not available). Routes on the profile device 0 (an output):
 * 0 speaker (availability unknown), 1 headphones (not available). The card starts with the profile given as argv[1], off by default.
 *
 * It takes the sets of Profile and Route (with the volumes of the route's Props, which it keeps per route), toggles the SERIAL flag
 * of its parameters, emits its info again, and prints one line per accepted set to stdout, flushed:
 *   profile INDEX save=0|1
 *   route INDEX device=DEVICE save=0|1 volumes=V1,V2,...      (`volumes=none` when the set had none)
 * It ends when its parent does (PR_SET_PDEATHSIG).
 *
 * Built by the test with `cc $(pkg-config --cflags --libs libpipewire-0.3) test_card.c` in the devshell.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <unistd.h>

#include <pipewire/pipewire.h>
#include <spa/monitor/device.h>
#include <spa/monitor/utils.h>
#include <spa/param/param.h>
#include <spa/param/profile.h>
#include <spa/param/route.h>
#include <spa/param/props.h>
#include <spa/pod/builder.h>
#include <spa/pod/iter.h>
#include <spa/utils/hook.h>

#define PROFILE_COUNT 3
#define ROUTE_COUNT 2

struct card {
	struct spa_device device;
	struct spa_hook_list hooks;
	struct pw_main_loop *loop;
	int profile;                     /* the active profile: 0 is off */
	int route;                       /* the active route on device 0, -1 when none */
	float volumes[ROUTE_COUNT][2];   /* the channel volumes of each route, as the last set gave them */
	int has_volumes[ROUTE_COUNT];
	int serial;                      /* toggled with each change of Profile or Route */
	struct pw_proxy *proxy;
};

static const char *profile_names[PROFILE_COUNT] = { "off", "analog", "headset" };
static const char *profile_titles[PROFILE_COUNT] = { "Off", "Analog Output", "Headset" };
static const int profile_available[PROFILE_COUNT] = { 2, 2, 1 }; /* SPA_PARAM_AVAILABILITY_yes, yes, no */
static const char *route_names[ROUTE_COUNT] = { "speaker", "headphones" };
static const char *route_titles[ROUTE_COUNT] = { "Speaker", "Headphones" };
static const int route_available[ROUTE_COUNT] = { 0, 1 }; /* unknown, no */

static void emit_info(struct card *card)
{
	static struct spa_param_info params[4];
	struct spa_dict_item items[] = {
		{ "media.class", "Audio/Device" },
		{ "device.name", "test_card" },
		{ "device.description", "Test Card" },
	};
	struct spa_dict dict = SPA_DICT_INIT(items, 3);
	struct spa_device_info info = { SPA_VERSION_DEVICE_INFO, SPA_DEVICE_CHANGE_MASK_PROPS | SPA_DEVICE_CHANGE_MASK_PARAMS, 0,
					&dict, params, 4 };
	params[0] = SPA_PARAM_INFO(SPA_PARAM_EnumProfile, SPA_PARAM_INFO_READ);
	params[1] = SPA_PARAM_INFO(SPA_PARAM_Profile, SPA_PARAM_INFO_READWRITE);
	params[2] = SPA_PARAM_INFO(SPA_PARAM_EnumRoute, SPA_PARAM_INFO_READ);
	params[3] = SPA_PARAM_INFO(SPA_PARAM_Route, SPA_PARAM_INFO_READWRITE);
	params[0].flags |= card->serial ? SPA_PARAM_INFO_SERIAL : 0;
	params[1].flags |= card->serial ? SPA_PARAM_INFO_SERIAL : 0;
	params[2].flags |= card->serial ? SPA_PARAM_INFO_SERIAL : 0;
	params[3].flags |= card->serial ? SPA_PARAM_INFO_SERIAL : 0;
	spa_device_emit_info(&card->hooks, &info);
}

/* The parameters as POD objects, one per result. */
static struct spa_pod *make_enum_profile(struct spa_pod_builder *b, int index)
{
	struct spa_pod_frame f;
	spa_pod_builder_push_object(b, &f, SPA_TYPE_OBJECT_ParamProfile, SPA_PARAM_EnumProfile);
	spa_pod_builder_add(b, SPA_PARAM_PROFILE_index, SPA_POD_Int(index), 0);
	spa_pod_builder_add(b, SPA_PARAM_PROFILE_name, SPA_POD_String(profile_names[index]), 0);
	spa_pod_builder_add(b, SPA_PARAM_PROFILE_description, SPA_POD_String(profile_titles[index]), 0);
	spa_pod_builder_add(b, SPA_PARAM_PROFILE_priority, SPA_POD_Int(index), 0);
	spa_pod_builder_add(b, SPA_PARAM_PROFILE_available, SPA_POD_Id(profile_available[index]), 0);
	if (index != 0) {
		/* The classes of a profile (as ALSA gives them): a struct of the count, then (class, number of nodes) pairs. Off has none. */
		struct spa_pod_frame c;
		spa_pod_builder_prop(b, SPA_PARAM_PROFILE_classes, 0);
		spa_pod_builder_push_struct(b, &c);
		spa_pod_builder_int(b, 1);
		spa_pod_builder_string(b, "Audio/Sink");
		spa_pod_builder_int(b, 1);
		spa_pod_builder_pop(b, &c);
	}
	spa_pod_builder_add(b, SPA_PARAM_PROFILE_save, SPA_POD_Bool(false), 0);
	return spa_pod_builder_pop(b, &f);
}

static struct spa_pod *make_profile(struct spa_pod_builder *b, int index)
{
	struct spa_pod_frame f;
	spa_pod_builder_push_object(b, &f, SPA_TYPE_OBJECT_ParamProfile, SPA_PARAM_Profile);
	spa_pod_builder_add(b, SPA_PARAM_PROFILE_index, SPA_POD_Int(index), 0);
	spa_pod_builder_add(b, SPA_PARAM_PROFILE_name, SPA_POD_String(profile_names[index]), 0);
	spa_pod_builder_add(b, SPA_PARAM_PROFILE_save, SPA_POD_Bool(false), 0);
	return spa_pod_builder_pop(b, &f);
}

static struct spa_pod *make_enum_route(struct spa_pod_builder *b, int index)
{
	struct spa_pod_frame f, arr;
	spa_pod_builder_push_object(b, &f, SPA_TYPE_OBJECT_ParamRoute, SPA_PARAM_EnumRoute);
	spa_pod_builder_add(b, SPA_PARAM_ROUTE_index, SPA_POD_Int(index), 0);
	spa_pod_builder_add(b, SPA_PARAM_ROUTE_direction, SPA_POD_Id(SPA_DIRECTION_OUTPUT), 0);
	spa_pod_builder_add(b, SPA_PARAM_ROUTE_device, SPA_POD_Int(0), 0);
	spa_pod_builder_add(b, SPA_PARAM_ROUTE_name, SPA_POD_String(route_names[index]), 0);
	spa_pod_builder_add(b, SPA_PARAM_ROUTE_description, SPA_POD_String(route_titles[index]), 0);
	spa_pod_builder_add(b, SPA_PARAM_ROUTE_priority, SPA_POD_Int(100 - index), 0);
	spa_pod_builder_add(b, SPA_PARAM_ROUTE_available, SPA_POD_Id(route_available[index]), 0);
	spa_pod_builder_prop(b, SPA_PARAM_ROUTE_profiles, 0);
	spa_pod_builder_push_array(b, &arr);
	spa_pod_builder_int(b, 1);
	spa_pod_builder_pop(b, &arr);
	spa_pod_builder_prop(b, SPA_PARAM_ROUTE_devices, 0);
	spa_pod_builder_push_array(b, &arr);
	spa_pod_builder_int(b, 0);
	spa_pod_builder_pop(b, &arr);
	return spa_pod_builder_pop(b, &f);
}

static struct spa_pod *make_route(struct spa_pod_builder *b, struct card *card, int index)
{
	struct spa_pod_frame f, props, arr;
	spa_pod_builder_push_object(b, &f, SPA_TYPE_OBJECT_ParamRoute, SPA_PARAM_Route);
	spa_pod_builder_add(b, SPA_PARAM_ROUTE_index, SPA_POD_Int(index), 0);
	spa_pod_builder_add(b, SPA_PARAM_ROUTE_direction, SPA_POD_Id(SPA_DIRECTION_OUTPUT), 0);
	spa_pod_builder_add(b, SPA_PARAM_ROUTE_device, SPA_POD_Int(0), 0);
	spa_pod_builder_add(b, SPA_PARAM_ROUTE_profile, SPA_POD_Int(card->profile), 0);
	spa_pod_builder_add(b, SPA_PARAM_ROUTE_save, SPA_POD_Bool(false), 0);
	spa_pod_builder_prop(b, SPA_PARAM_ROUTE_props, 0);
	spa_pod_builder_push_object(b, &props, SPA_TYPE_OBJECT_Props, SPA_PARAM_Props);
	spa_pod_builder_prop(b, SPA_PROP_channelVolumes, 0);
	spa_pod_builder_push_array(b, &arr);
	for (int i = 0; i < 2; i++)
		spa_pod_builder_float(b, card->has_volumes[index] ? card->volumes[index][i] : 1.0f);
	spa_pod_builder_pop(b, &arr);
	spa_pod_builder_pop(b, &props);
	return spa_pod_builder_pop(b, &f);
}

/* The number of items of a param id: profiles, profile routes, the active route (none while off). */
static uint32_t param_count(const struct card *card, uint32_t id)
{
	switch (id) {
	case SPA_PARAM_EnumProfile: return PROFILE_COUNT;
	case SPA_PARAM_Profile: return 1;
	case SPA_PARAM_EnumRoute: return ROUTE_COUNT;
	case SPA_PARAM_Route: return card->profile != 0 && card->route >= 0 ? 1 : 0;
	default: return 0;
	}
}

/* Sends one enumerated item (index `i` of the param `id`) as a result with the sequence number. */
static void send_param(struct card *card, int seq, uint32_t id, uint32_t i, uint8_t *buf, size_t size)
{
	struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, size);
	struct spa_result_device_params result;
	struct spa_pod *pod = NULL;
	uint32_t count = param_count(card, id);
	switch (id) {
	case SPA_PARAM_EnumProfile: pod = make_enum_profile(&b, i); break;
	case SPA_PARAM_Profile: pod = make_profile(&b, card->profile); break;
	case SPA_PARAM_EnumRoute: pod = make_enum_route(&b, i); break;
	case SPA_PARAM_Route: pod = make_route(&b, card, card->route); break;
	default: return;
	}
	result.id = id;
	result.index = i;
	result.next = i + 1 < count ? i + 1 : count;
	result.param = pod;
	spa_device_emit_result(&card->hooks, seq, 0, SPA_RESULT_TYPE_DEVICE_PARAMS, &result);
}

static int device_add_listener(void *object, struct spa_hook *listener, const struct spa_device_events *events, void *data)
{
	struct card *card = object;
	spa_hook_list_append(&card->hooks, listener, events, data);
	emit_info(card);
	return 0;
}

static int device_sync(void *object, int seq)
{
	struct card *card = object;
	spa_device_emit_result(&card->hooks, seq, 0, 0, NULL);
	return 0;
}

/* Like a SPA device does: every item from `index`, at most `max`, is sent as a result before this returns. */
static int device_enum_params(void *object, int seq, uint32_t id, uint32_t index, uint32_t max, const struct spa_pod *filter)
{
	struct card *card = object;
	uint8_t buf[2048];
	uint32_t count = param_count(card, id);
	(void)filter;
	if (id != SPA_PARAM_EnumProfile && id != SPA_PARAM_Profile && id != SPA_PARAM_EnumRoute && id != SPA_PARAM_Route)
		return -ENOENT;
	for (uint32_t i = index; i < count && i - index < max; i++)
		send_param(card, seq, id, i, buf, sizeof(buf));
	return 0;
}

/* Reads a float array of a Props object's channel volumes; returns the count, 0 when there is none. */
static uint32_t read_volumes(const struct spa_pod_object *props, float out[2])
{
	const struct spa_pod_prop *prop;
	uint32_t n = 0;
	SPA_POD_OBJECT_FOREACH(props, prop) {
		if (prop->key != SPA_PROP_channelVolumes) continue;
		uint32_t count = 0;
		const float *values = spa_pod_get_array(&prop->value, &count);
		for (uint32_t i = 0; values && i < count && i < 2; i++) out[i] = values[i];
		n = values ? (count < 2 ? count : 2) : 0;
	}
	return n;
}

static void print_volumes(const float v[2], uint32_t n)
{
	if (n == 0) { printf("volumes=none"); return; }
	printf("volumes=");
	for (uint32_t i = 0; i < n; i++) printf(i ? ",%.3f" : "%.3f", v[i]);
}

static void changed(struct card *card)
{
	card->serial ^= 1;
	emit_info(card);
}

static int device_set_param(void *object, uint32_t id, uint32_t flags, const struct spa_pod *param)
{
	struct card *card = object;
	const struct spa_pod_object *obj = (const struct spa_pod_object *)param;
	const struct spa_pod_prop *prop;
	int32_t index = -1, device = -1;
	bool value = false;
	int save = 0;
	float volumes[2] = { 0, 0 };
	uint32_t n_volumes = 0;
	(void)flags;
	if (!param || param->type != SPA_TYPE_Object) return -EINVAL;
	SPA_POD_OBJECT_FOREACH(obj, prop) {
		switch (prop->key) {
		/* SPA_PARAM_PROFILE_index and SPA_PARAM_ROUTE_index are both 1 */
		case SPA_PARAM_ROUTE_index:
			spa_pod_get_int(&prop->value, &index);
			break;
		case SPA_PARAM_ROUTE_device:
			spa_pod_get_int(&prop->value, &device);
			break;
		case SPA_PARAM_PROFILE_save:
		case SPA_PARAM_ROUTE_save:
			spa_pod_get_bool(&prop->value, &value);
			save = value ? 1 : 0;
			break;
		case SPA_PARAM_ROUTE_props:
			if (prop->value.type == SPA_TYPE_Object)
				n_volumes = read_volumes((const struct spa_pod_object *)&prop->value, volumes);
			break;
		default:
			break;
		}
	}
	if (id == SPA_PARAM_Profile) {
		if (index < 0 || index >= PROFILE_COUNT) return -EINVAL;
		card->profile = index;
		if (card->profile == 0) card->route = -1;
		else if (card->route < 0) card->route = 0;
		printf("profile %d save=%d\n", index, save);
		fflush(stdout);
		changed(card);
		return 0;
	}
	if (id == SPA_PARAM_Route) {
		if (index < 0 || index >= ROUTE_COUNT || card->profile == 0) return -EINVAL;
		if (device != 0) return -EINVAL;
		if (n_volumes > 0) {
			for (uint32_t i = 0; i < n_volumes; i++) card->volumes[index][i] = volumes[i];
			card->has_volumes[index] = 1;
		}
		card->route = index;
		printf("route %d device=%d save=%d ", index, device, save);
		print_volumes(volumes, n_volumes);
		printf("\n");
		fflush(stdout);
		changed(card);
		return 0;
	}
	return -ENOENT;
}

static const struct spa_device_methods device_methods = {
	SPA_VERSION_DEVICE_METHODS,
	.add_listener = device_add_listener,
	.sync = device_sync,
	.enum_params = device_enum_params,
	.set_param = device_set_param,
};

int main(int argc, char **argv)
{
	struct card card;
	struct pw_context *context;
	struct pw_core *core;
	struct spa_dict_item items[] = {
		{ "media.class", "Audio/Device" },
		{ "device.name", "test_card" },
		{ "device.description", "Test Card" },
	};
	struct spa_dict props = SPA_DICT_INIT(items, 3);

	/* The parent is the test; the card ends with it. */
	prctl(PR_SET_PDEATHSIG, SIGKILL);
	memset(&card, 0, sizeof(card));
	/* The profile that the card starts with (argv[1], default 0: off). */
	card.profile = argc > 1 ? atoi(argv[1]) : 0;
	if (card.profile < 0 || card.profile >= PROFILE_COUNT) return 2;
	card.route = card.profile != 0 ? 0 : -1;
	spa_hook_list_init(&card.hooks);
	card.device.iface = SPA_INTERFACE_INIT(SPA_TYPE_INTERFACE_Device, SPA_VERSION_DEVICE, &device_methods, &card);

	pw_init(NULL, NULL);
	card.loop = pw_main_loop_new(NULL);
	if (!card.loop) return 1;
	context = pw_context_new(pw_main_loop_get_loop(card.loop), NULL, 0);
	if (!context) return 1;
	core = pw_context_connect(context, NULL, 0);
	if (!core) {
		fprintf(stderr, "test_card: cannot connect to PipeWire\n");
		return 1;
	}
	card.proxy = pw_core_export(core, SPA_TYPE_INTERFACE_Device, &props, &card.device, 0);
	if (!card.proxy) {
		fprintf(stderr, "test_card: cannot export the device\n");
		return 1;
	}
	pw_main_loop_run(card.loop);
	return 0;
}
