"""Patch SDL 3.2.10's Vulkan GPU backend (idempotent). Found with the Khronos validation layer.

Bug 1: the semaphore a submission signals for presentation is chosen per frame in flight, not per
swapchain image. A frame can reuse one while the swapchain image that last waited on it has
not been acquired again, so it may still be in use by the presentation engine
(VUID-vkQueueSubmit-pSignalSemaphores-00067). Drivers that track this strictly can hang or fail
the submission.

Fix: one "render finished" semaphore per swapchain image, chosen by the acquired image's index.
That is the approach the Vulkan guide recommends (and later SDL releases use).

Bug 2: when a new allocation finds memory fragmented, the next present defragments: textures move
to new memory with a copy, the old images stay in TRANSFER_SRC layout and are destroyed later.
Command buffers being recorded on other threads at that moment (Galaxy2Coop's render thread
records while the window thread presents) still use the old images: they sample an image in
the wrong layout (VUID-vkCmdDraw-None-09600) that is about to be freed.

Fix: no defragmentation. Fragmented memory stays allocated, which costs some memory, not
correctness.

Bug 3: SDL_WaitForGPUIdle (VULKAN_Wait) calls vkDeviceWaitIdle before it takes the submit lock.
vkDeviceWaitIdle needs every queue to itself, so a submission on another thread at that moment
breaks the rule (UNASSIGNED-Threading-MultipleThreads-Write: vkQueueSubmit against
vkDeviceWaitIdle). Galaxy2Coop does both: Dear ImGui's SDL GPU backend waits for the GPU on the
window thread whenever its vertex buffer grows (more of the overlay at once: name tags, the
Tab list), and a swapchain rebuild (a resized window) waits the same way, while the game's
render thread submits. Drivers that rely on the rule can crash or hang.

Fix: hold the submit lock across vkDeviceWaitIdle. SDL's mutexes are recursive, so the paths
that already hold it (a swapchain rebuild during a submission) still work.

Change 4 (G2C_SDL_KEEP_BINDS, 0 = SDL's own behaviour): binding a graphics pipeline whose resource
layout (and so VkPipelineLayout) is the one of the pipeline bound before in the same render pass no
longer marks every descriptor set and uniform offset as needing a rebind; descriptor sets stay
bound across pipelines with compatible layouts. The first pipeline of a pass still binds all.

Usage: python patch_sdl_vulkan.py <SDL source dir>
"""
import os
import sys

MARK_SEM = '/* galaxy2coop: per-image present semaphores */'
MARK_DEFRAG = '/* galaxy2coop: no defragmentation */'
MARK_WAIT = '/* galaxy2coop: wait idle under the submit lock */'
MARK_KEEP = '/* galaxy2coop: keep bindings across pipelines */'


def main():
    path = os.path.join(sys.argv[1], 'src', 'gpu', 'vulkan', 'SDL_gpu_vulkan.c')
    s = open(path, encoding='utf-8').read()
    orig = s

    def rep(a, b):
        nonlocal s
        if s.count(a) != 1:
            raise SystemExit('patch_sdl_vulkan: anchor not found once: ' + a[:70])
        s = s.replace(a, b, 1)

    if MARK_SEM not in s:
        rep('''    VkSemaphore renderFinishedSemaphore[MAX_FRAMES_IN_FLIGHT];
''', '''    ''' + MARK_SEM + '''
#define G2C_MAX_SWAPCHAIN_IMAGES 16
    VkSemaphore renderFinishedSemaphore[G2C_MAX_SWAPCHAIN_IMAGES]; // one per swapchain image
''')
        # Destroy: all of them, past MAX_FRAMES_IN_FLIGHT too.
        rep('''        if (windowData->renderFinishedSemaphore[i]) {
            renderer->vkDestroySemaphore(
                renderer->logicalDevice,
                windowData->renderFinishedSemaphore[i],
                NULL);
            windowData->renderFinishedSemaphore[i] = VK_NULL_HANDLE;
        }
    }
''', '''    }
    for (i = 0; i < G2C_MAX_SWAPCHAIN_IMAGES; i += 1) {
        if (windowData->renderFinishedSemaphore[i]) {
            renderer->vkDestroySemaphore(
                renderer->logicalDevice,
                windowData->renderFinishedSemaphore[i],
                NULL);
            windowData->renderFinishedSemaphore[i] = VK_NULL_HANDLE;
        }
    }
''')
        # Create: the frames-in-flight loop makes the first MAX_FRAMES_IN_FLIGHT; add the rest.
        rep('''        windowData->inFlightFences[i] = NULL;
    }

    windowData->needsSwapchainRecreate = false;
    return true;
}''', '''        windowData->inFlightFences[i] = NULL;
    }

    for (i = MAX_FRAMES_IN_FLIGHT; i < SDL_min(windowData->imageCount, G2C_MAX_SWAPCHAIN_IMAGES); i += 1) {
        vulkanResult = renderer->vkCreateSemaphore(
            renderer->logicalDevice,
            &semaphoreCreateInfo,
            NULL,
            &windowData->renderFinishedSemaphore[i]);
        if (vulkanResult != VK_SUCCESS) {
            renderer->vkDestroySurfaceKHR(
                renderer->instance,
                windowData->surface,
                NULL);
            renderer->vkDestroySwapchainKHR(
                renderer->logicalDevice,
                windowData->swapchain,
                NULL);
            windowData->surface = VK_NULL_HANDLE;
            windowData->swapchain = VK_NULL_HANDLE;
            CHECK_VULKAN_ERROR_AND_RETURN(vulkanResult, vkCreateSemaphore, false);
        }
    }

    windowData->needsSwapchainRecreate = false;
    return true;
}''')
        # Signal and wait by the acquired image's index.
        rep('''    vulkanCommandBuffer->signalSemaphores[vulkanCommandBuffer->signalSemaphoreCount] =
        windowData->renderFinishedSemaphore[windowData->frameCounter];''',
            '''    vulkanCommandBuffer->signalSemaphores[vulkanCommandBuffer->signalSemaphoreCount] =
        windowData->renderFinishedSemaphore[swapchainImageIndex % G2C_MAX_SWAPCHAIN_IMAGES];''')
        rep('''            &presentData->windowData->renderFinishedSemaphore[presentData->windowData->frameCounter];''',
            '''            &presentData->windowData->renderFinishedSemaphore[presentData->swapchainImageIndex % G2C_MAX_SWAPCHAIN_IMAGES];''')

    if MARK_DEFRAG not in s:
        rep('''    // Defrag!
    if (
        presenting &&''', '''    // Defrag!
    ''' + MARK_DEFRAG + '''
    if (
        false &&
        presenting &&''')

    if MARK_WAIT not in s:
        rep('''    result = renderer->vkDeviceWaitIdle(renderer->logicalDevice);

    CHECK_VULKAN_ERROR_AND_RETURN(result, vkDeviceWaitIdle, false);

    SDL_LockMutex(renderer->submitLock);
''', '''    ''' + MARK_WAIT + '''
    SDL_LockMutex(renderer->submitLock);

    result = renderer->vkDeviceWaitIdle(renderer->logicalDevice);

    if (result != VK_SUCCESS) {
        SDL_UnlockMutex(renderer->submitLock);
    }
    CHECK_VULKAN_ERROR_AND_RETURN(result, vkDeviceWaitIdle, false);
''')

    if MARK_KEEP not in s:
        rep('''static void VULKAN_BindGraphicsPipeline(
    SDL_GPUCommandBuffer *commandBuffer,
    SDL_GPUGraphicsPipeline *graphicsPipeline)
{
    VulkanCommandBuffer *vulkanCommandBuffer = (VulkanCommandBuffer *)commandBuffer;
    VulkanRenderer *renderer = vulkanCommandBuffer->renderer;
    VulkanGraphicsPipeline *pipeline = (VulkanGraphicsPipeline *)graphicsPipeline;
''', '''static int g2cKeepBinds = -1;

static void VULKAN_BindGraphicsPipeline(
    SDL_GPUCommandBuffer *commandBuffer,
    SDL_GPUGraphicsPipeline *graphicsPipeline)
{
    VulkanCommandBuffer *vulkanCommandBuffer = (VulkanCommandBuffer *)commandBuffer;
    VulkanRenderer *renderer = vulkanCommandBuffer->renderer;
    VulkanGraphicsPipeline *pipeline = (VulkanGraphicsPipeline *)graphicsPipeline;
    ''' + MARK_KEEP + '''
    if (g2cKeepBinds < 0) {
        const char *keepValue = SDL_getenv("G2C_SDL_KEEP_BINDS");
        g2cKeepBinds = (keepValue != NULL && SDL_atoi(keepValue) == 0) ? 0 : 1;
    }
    /* Same resource layout as the pipeline bound before in this pass: the sets stay bound. */
    bool keepBinds = g2cKeepBinds != 0 && vulkanCommandBuffer->currentGraphicsPipeline != NULL &&
                     vulkanCommandBuffer->currentGraphicsPipeline->resourceLayout == pipeline->resourceLayout;
''')
        rep('''    // Mark bindings as needed
    vulkanCommandBuffer->needNewVertexResourceDescriptorSet = true;
    vulkanCommandBuffer->needNewFragmentResourceDescriptorSet = true;
    vulkanCommandBuffer->needNewVertexUniformDescriptorSet = true;
    vulkanCommandBuffer->needNewFragmentUniformDescriptorSet = true;
    vulkanCommandBuffer->needNewVertexUniformOffsets = true;
    vulkanCommandBuffer->needNewFragmentUniformOffsets = true;
}

static void VULKAN_BindVertexBuffers(''', '''    // Mark bindings as needed
    if (!keepBinds) {
        vulkanCommandBuffer->needNewVertexResourceDescriptorSet = true;
        vulkanCommandBuffer->needNewFragmentResourceDescriptorSet = true;
        vulkanCommandBuffer->needNewVertexUniformDescriptorSet = true;
        vulkanCommandBuffer->needNewFragmentUniformDescriptorSet = true;
        vulkanCommandBuffer->needNewVertexUniformOffsets = true;
        vulkanCommandBuffer->needNewFragmentUniformOffsets = true;
    }
}

static void VULKAN_BindVertexBuffers(''')

    if s != orig:
        open(path, 'w', encoding='utf-8').write(s)
        print('patch_sdl_vulkan: patched', path)
    else:
        print('patch_sdl_vulkan: already patched')


if __name__ == '__main__':
    main()
