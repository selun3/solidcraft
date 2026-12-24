// Linux test layer. Enable only on a device with deviceMemoryReport support.
#include <vulkan/vk_layer.h>
#include <atomic>
#include <cstdio>
#include <cstring>
#include <ctime>
#include <mutex>
#include <unordered_map>
#include <vector>

namespace {
struct Instance {
    VkInstance handle;
    PFN_vkGetInstanceProcAddr next;
};
std::mutex lock;
std::unordered_map<void*, Instance> instances;
std::unordered_map<void*, PFN_vkGetDeviceProcAddr> devices;
std::atomic<uintptr_t> serial{0};

template<class T> void* key(T value) {
    void* k;
    std::memcpy(&k, value, sizeof(k));
    return k;
}

template<class T> T* chain(const void* ptr, VkStructureType type) {
    auto link = static_cast<T*>(const_cast<void*>(ptr));
    while (link && (link->sType != type || link->function != VK_LAYER_LINK_INFO))
        link = static_cast<T*>(const_cast<void*>(link->pNext));
    return link;
}

void VKAPI_CALL report(const VkDeviceMemoryReportCallbackDataEXT* data, void* tag) {
    timespec ts{};
    clock_gettime(CLOCK_MONOTONIC, &ts);
    std::fprintf(stderr, "sc_mem %lld %zu %d %llu %llu %d %u\n",
                 ts.tv_sec * 1000000000LL + ts.tv_nsec, reinterpret_cast<uintptr_t>(tag),
                 int(data->type), (unsigned long long)data->memoryObjectId,
                 (unsigned long long)data->size, int(data->objectType), data->heapIndex);
}

VkResult VKAPI_CALL instance(const VkInstanceCreateInfo* info, const VkAllocationCallbacks* alloc, VkInstance* out) {
    auto link = chain<VkLayerInstanceCreateInfo>(info->pNext, VK_STRUCTURE_TYPE_LOADER_INSTANCE_CREATE_INFO);
    if (!link || !link->u.pLayerInfo) return VK_ERROR_INITIALIZATION_FAILED;
    auto next = link->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    link->u.pLayerInfo = link->u.pLayerInfo->pNext;
    auto create = reinterpret_cast<PFN_vkCreateInstance>(next(nullptr, "vkCreateInstance"));
    if (!create) return VK_ERROR_INITIALIZATION_FAILED;
    auto result = create(info, alloc, out);
    if (result == VK_SUCCESS) {
        std::lock_guard guard(lock);
        instances[key(*out)] = {*out, next};
    }
    return result;
}

VkResult VKAPI_CALL device(VkPhysicalDevice gpu, const VkDeviceCreateInfo* info,
                          const VkAllocationCallbacks* alloc, VkDevice* out) {
    auto link = chain<VkLayerDeviceCreateInfo>(info->pNext, VK_STRUCTURE_TYPE_LOADER_DEVICE_CREATE_INFO);
    if (!link || !link->u.pLayerInfo) return VK_ERROR_INITIALIZATION_FAILED;
    auto gi = link->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    auto gd = link->u.pLayerInfo->pfnNextGetDeviceProcAddr;
    link->u.pLayerInfo = link->u.pLayerInfo->pNext;
    VkInstance owner;
    {
        std::lock_guard guard(lock);
        auto it = instances.find(key(gpu));
        if (it == instances.end()) return VK_ERROR_INITIALIZATION_FAILED;
        owner = it->second.handle;
    }
    auto create = reinterpret_cast<PFN_vkCreateDevice>(gi(owner, "vkCreateDevice"));
    if (!create) return VK_ERROR_INITIALIZATION_FAILED;
    auto config = *info;
    std::vector<const char*> names;
    for (uint32_t i = 0; i < info->enabledExtensionCount; ++i) {
        auto name = info->ppEnabledExtensionNames[i];
        if (!std::strcmp(name, VK_EXT_DEVICE_MEMORY_REPORT_EXTENSION_NAME))
            return VK_ERROR_FEATURE_NOT_PRESENT; // do not duplicate a caller's feature chain
        names.push_back(name);
    }
    names.push_back(VK_EXT_DEVICE_MEMORY_REPORT_EXTENSION_NAME);
    config.enabledExtensionCount = names.size();
    config.ppEnabledExtensionNames = names.data();
    VkPhysicalDeviceDeviceMemoryReportFeaturesEXT enabled{
        VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DEVICE_MEMORY_REPORT_FEATURES_EXT, const_cast<void*>(config.pNext), VK_TRUE};
    VkDeviceDeviceMemoryReportCreateInfoEXT callback{
        VK_STRUCTURE_TYPE_DEVICE_DEVICE_MEMORY_REPORT_CREATE_INFO_EXT, &enabled, 0,
        report, reinterpret_cast<void*>(++serial)};
    config.pNext = &callback;
    auto result = create(gpu, &config, alloc, out);
    if (result == VK_SUCCESS) {
        std::lock_guard guard(lock);
        devices[key(*out)] = gd;
    }
    return result;
}

PFN_vkGetDeviceProcAddr dispatch(VkDevice obj) {
    std::lock_guard guard(lock);
    auto it = devices.find(key(obj));
    return it == devices.end() ? nullptr : it->second;
}

void buffer_event(VkDevice obj, VkBuffer handle, int type, VkDeviceSize size) {
    timespec ts{};
    clock_gettime(CLOCK_MONOTONIC, &ts);
    std::fprintf(stderr, "sc_buf %lld %zu %d %zu %llu\n",
                 ts.tv_sec * 1000000000LL + ts.tv_nsec, reinterpret_cast<uintptr_t>(obj),
                 type, reinterpret_cast<uintptr_t>(handle), (unsigned long long)size);
}

VkResult VKAPI_CALL make_buffer(VkDevice obj, const VkBufferCreateInfo* info,
                               const VkAllocationCallbacks* alloc, VkBuffer* out) {
    auto create = reinterpret_cast<PFN_vkCreateBuffer>(dispatch(obj)(obj, "vkCreateBuffer"));
    auto result = create(obj, info, alloc, out);
    if (result == VK_SUCCESS) buffer_event(obj, *out, 0, info->size);
    return result;
}

void VKAPI_CALL drop_buffer(VkDevice obj, VkBuffer buf, const VkAllocationCallbacks* alloc) {
    auto destroy = reinterpret_cast<PFN_vkDestroyBuffer>(dispatch(obj)(obj, "vkDestroyBuffer"));
    // Log the request before forwarding: handles may be reused immediately.
    if (buf) buffer_event(obj, buf, 1, 0);
    destroy(obj, buf, alloc);
}

void VKAPI_CALL drop_device(VkDevice obj, const VkAllocationCallbacks* alloc) {
    auto destroy = reinterpret_cast<PFN_vkDestroyDevice>(dispatch(obj)(obj, "vkDestroyDevice"));
    {
        std::lock_guard guard(lock);
        devices.erase(key(obj));
    }
    destroy(obj, alloc);
}

void VKAPI_CALL drop_instance(VkInstance obj, const VkAllocationCallbacks* alloc) {
    PFN_vkGetInstanceProcAddr next;
    {
        std::lock_guard guard(lock);
        next = instances.at(key(obj)).next;
        instances.erase(key(obj));
    }
    reinterpret_cast<PFN_vkDestroyInstance>(next(obj, "vkDestroyInstance"))(obj, alloc);
}

PFN_vkVoidFunction intercept(const char* name) {
    if (!std::strcmp(name, "vkCreateBuffer")) return reinterpret_cast<PFN_vkVoidFunction>(make_buffer);
    if (!std::strcmp(name, "vkDestroyBuffer")) return reinterpret_cast<PFN_vkVoidFunction>(drop_buffer);
    if (!std::strcmp(name, "vkDestroyDevice")) return reinterpret_cast<PFN_vkVoidFunction>(drop_device);
    return nullptr;
}

PFN_vkVoidFunction VKAPI_CALL get_device(VkDevice obj, const char* name) {
    if (!std::strcmp(name, "vkGetDeviceProcAddr")) return reinterpret_cast<PFN_vkVoidFunction>(get_device);
    if (!obj) return nullptr;
    if (auto proc = intercept(name)) return proc;
    auto next = dispatch(obj);
    return next ? next(obj, name) : nullptr;
}

PFN_vkVoidFunction VKAPI_CALL get_instance(VkInstance obj, const char* name) {
    if (!std::strcmp(name, "vkGetInstanceProcAddr")) return reinterpret_cast<PFN_vkVoidFunction>(get_instance);
    if (!std::strcmp(name, "vkGetDeviceProcAddr")) return reinterpret_cast<PFN_vkVoidFunction>(get_device);
    if (!std::strcmp(name, "vkCreateInstance")) return reinterpret_cast<PFN_vkVoidFunction>(instance);
    if (!std::strcmp(name, "vkCreateDevice")) return reinterpret_cast<PFN_vkVoidFunction>(device);
    if (!obj) return nullptr;
    if (!std::strcmp(name, "vkDestroyInstance")) return reinterpret_cast<PFN_vkVoidFunction>(drop_instance);
    if (auto proc = intercept(name)) return proc;
    PFN_vkGetInstanceProcAddr next;
    {
        std::lock_guard guard(lock);
        auto it = instances.find(key(obj));
        if (it == instances.end()) return nullptr;
        next = it->second.next;
    }
    return next(obj, name);
}
}

extern "C" VkResult VKAPI_CALL vkNegotiateLoaderLayerInterfaceVersion(VkNegotiateLayerInterface* api) {
    if (api->loaderLayerInterfaceVersion < 2) return VK_ERROR_INITIALIZATION_FAILED;
    api->loaderLayerInterfaceVersion = 2;
    api->pfnGetInstanceProcAddr = get_instance;
    api->pfnGetDeviceProcAddr = get_device;
    api->pfnGetPhysicalDeviceProcAddr = nullptr;
    return VK_SUCCESS;
}
