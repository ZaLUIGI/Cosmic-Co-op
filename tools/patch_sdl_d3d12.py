"""Patch SDL 3.2.10's D3D12 GPU backend descriptor-heap handling (idempotent).

Bug: when a GPU descriptor heap overflows in the middle of binding a draw's resources,
D3D12_INTERNAL_SetGPUDescriptorHeaps switches *both* heaps but leaves descriptor tables that
were already set for this draw (e.g. vertex storage buffers, written before the fragment
samplers that overflow the 2048-entry sampler heap) pointing into heaps that are no longer
bound, so shaders read garbage. The overflow check also ignores how many descriptors are about
to be written.

Fix: check capacity against the descriptors to be written, mark every table dirty when heaps
switch, and re-run the graphics/compute resource binding if heaps switched during it.

Bug 2: D3D12_INTERNAL_PushUniformData computes the block size on the current uniform buffer,
then, when that buffer is full, switches to a fresh one from the pool whose currentBlockSize is
0, so writeOffset does not advance after the first push into it: the next push overwrites that
data and the draw issued in between reads the following draw's uniforms (one draw every ~127
pushes per stage; with GPU XF that draw is transformed with another draw's header).

Fix: recompute the block size after switching buffers.

Bug 3: when heaps switch, the previous pair is never returned to the pool, so every overflow leaks
two shader-visible heaps until CreateDescriptorHeap fails and the next bind dereferences NULL.

Fix: keep the replaced heaps on the command buffer and return them when it is cleaned up.

Usage: python patch_sdl_d3d12.py <SDL source dir>
"""
import os
import sys

MARK = '/* galaxy2coop: descriptor heap switch fix */'
MARK_UB = '/* galaxy2coop: uniform buffer rollover fix */'
MARK_HEAP = '/* galaxy2coop: descriptor heap leak fix */'


def main():
    path = os.path.join(sys.argv[1], 'src', 'gpu', 'd3d12', 'SDL_gpu_d3d12.c')
    s = open(path, encoding='utf-8').read()
    orig = s
    def rep(a, b):
        nonlocal s
        if a not in s:
            raise SystemExit('patch_sdl_d3d12: anchor not found: ' + a[:60])
        s = s.replace(a, b, 1)
    if MARK_UB not in s:
        rep('''    uniformBuffer->drawOffset = uniformBuffer->writeOffset;

    SDL_memcpy(''', '''    ''' + MARK_UB + '''
    /* A buffer fresh from the pool has currentBlockSize 0. */
    uniformBuffer->currentBlockSize = D3D12_INTERNAL_Align(length, 256);

    uniformBuffer->drawOffset = uniformBuffer->writeOffset;

    SDL_memcpy(''')
    if MARK_HEAP not in s:
        rep('''    D3D12DescriptorHeap *gpuDescriptorHeaps[D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER + 1];
''', '''    D3D12DescriptorHeap *gpuDescriptorHeaps[D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER + 1];
    ''' + MARK_HEAP + '''
    D3D12DescriptorHeap **retiredDescriptorHeaps;
    Uint32 retiredDescriptorHeapCount;
    Uint32 retiredDescriptorHeapCapacity;
''')
        rep('''    viewHeap = D3D12_INTERNAL_AcquireGPUDescriptorHeapFromPool(''', '''    /* The GPU may still read the heaps being replaced: they go back when this buffer is done. */
    for (int i = 0; i < 2; i += 1) {
        if (commandBuffer->gpuDescriptorHeaps[i] != NULL) {
            if (commandBuffer->retiredDescriptorHeapCount >= commandBuffer->retiredDescriptorHeapCapacity) {
                commandBuffer->retiredDescriptorHeapCapacity = commandBuffer->retiredDescriptorHeapCapacity ? commandBuffer->retiredDescriptorHeapCapacity * 2 : 16;
                commandBuffer->retiredDescriptorHeaps = (D3D12DescriptorHeap **)SDL_realloc(
                    commandBuffer->retiredDescriptorHeaps,
                    commandBuffer->retiredDescriptorHeapCapacity * sizeof(D3D12DescriptorHeap *));
            }
            commandBuffer->retiredDescriptorHeaps[commandBuffer->retiredDescriptorHeapCount] = commandBuffer->gpuDescriptorHeaps[i];
            commandBuffer->retiredDescriptorHeapCount += 1;
        }
    }

    viewHeap = D3D12_INTERNAL_AcquireGPUDescriptorHeapFromPool(''')
        rep('''    // Return descriptor heaps to pool
''', '''    // Return descriptor heaps to pool
    for (Uint32 i = 0; i < commandBuffer->retiredDescriptorHeapCount; i += 1) {
        D3D12_INTERNAL_ReturnGPUDescriptorHeapToPool(renderer, commandBuffer->retiredDescriptorHeaps[i]);
    }
    commandBuffer->retiredDescriptorHeapCount = 0;
''')
        rep('''    SDL_free(commandBuffer->presentDatas);
''', '''    SDL_free(commandBuffer->retiredDescriptorHeaps);
    SDL_free(commandBuffer->presentDatas);
''')
    if MARK in s:
        if s != orig:
            open(path, 'w', encoding='utf-8', newline='').write(s)
            print('SDL D3D12 uniform buffer patch applied')
        else:
            print('SDL D3D12 patch already applied')
        return

    rep('''    ID3D12GraphicsCommandList_SetDescriptorHeaps(
        commandBuffer->graphicsCommandList,
        2,
        heaps);
}''', '''    ID3D12GraphicsCommandList_SetDescriptorHeaps(
        commandBuffer->graphicsCommandList,
        2,
        heaps);

    ''' + MARK + '''
    /* Every descriptor table set so far points into the previous heaps. */
    commandBuffer->needVertexSamplerBind = true;
    commandBuffer->needVertexStorageTextureBind = true;
    commandBuffer->needVertexStorageBufferBind = true;
    commandBuffer->needFragmentSamplerBind = true;
    commandBuffer->needFragmentStorageTextureBind = true;
    commandBuffer->needFragmentStorageBufferBind = true;
    commandBuffer->needComputeSamplerBind = true;
    commandBuffer->needComputeReadOnlyStorageTextureBind = true;
    commandBuffer->needComputeReadOnlyStorageBufferBind = true;
}''')
    rep('''    if (commandBuffer->gpuDescriptorHeaps[heapType]->currentDescriptorIndex >= commandBuffer->gpuDescriptorHeaps[heapType]->maxDescriptors) {''',
        '''    if (commandBuffer->gpuDescriptorHeaps[heapType]->currentDescriptorIndex + resourceHandleCount > commandBuffer->gpuDescriptorHeaps[heapType]->maxDescriptors) {''')
    rep('''static void D3D12_INTERNAL_BindGraphicsResources(
    D3D12CommandBuffer *commandBuffer)
{''', '''static void D3D12_INTERNAL_BindGraphicsResourcesOnce(
    D3D12CommandBuffer *commandBuffer)
{''')
    rep('''static void D3D12_DrawIndexedPrimitives(''', '''static void D3D12_INTERNAL_BindGraphicsResources(
    D3D12CommandBuffer *commandBuffer)
{
    D3D12DescriptorHeap *viewHeap = commandBuffer->gpuDescriptorHeaps[0];
    D3D12DescriptorHeap *samplerHeap = commandBuffer->gpuDescriptorHeaps[1];
    D3D12_INTERNAL_BindGraphicsResourcesOnce(commandBuffer);
    if (viewHeap != NULL && (commandBuffer->gpuDescriptorHeaps[0] != viewHeap || commandBuffer->gpuDescriptorHeaps[1] != samplerHeap)) {
        /* Heaps switched mid-bind: rebind everything into the new heaps. */
        D3D12_INTERNAL_BindGraphicsResourcesOnce(commandBuffer);
    }
}

static void D3D12_DrawIndexedPrimitives(''')
    rep('''static void D3D12_INTERNAL_BindComputeResources(
    D3D12CommandBuffer *commandBuffer)
{''', '''static void D3D12_INTERNAL_BindComputeResourcesOnce(
    D3D12CommandBuffer *commandBuffer)
{''')
    # The compute wrapper goes right before the first function that calls it.
    i = s.index('D3D12_INTERNAL_BindComputeResources(d3d12CommandBuffer);')
    j = s.rindex('\nstatic void ', 0, i)
    s = s[:j] + '''
static void D3D12_INTERNAL_BindComputeResources(
    D3D12CommandBuffer *commandBuffer)
{
    D3D12DescriptorHeap *viewHeap = commandBuffer->gpuDescriptorHeaps[0];
    D3D12DescriptorHeap *samplerHeap = commandBuffer->gpuDescriptorHeaps[1];
    D3D12_INTERNAL_BindComputeResourcesOnce(commandBuffer);
    if (viewHeap != NULL && (commandBuffer->gpuDescriptorHeaps[0] != viewHeap || commandBuffer->gpuDescriptorHeaps[1] != samplerHeap)) {
        D3D12_INTERNAL_BindComputeResourcesOnce(commandBuffer);
    }
}
''' + s[j:]
    open(path, 'w', encoding='utf-8', newline='').write(s)
    print('SDL D3D12 patch applied')


if __name__ == '__main__':
    main()
