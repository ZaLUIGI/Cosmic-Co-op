#pragma once

// Where the launcher's 2D drawing goes: coloured, textured triangles with alpha or additive
// blending. The window draws through GpuCanvas (on the game's GPU device); the headless layout
// tool draws through SdlRendererCanvas (an SDL software renderer).

#include <SDL3/SDL.h>

#include <cstdint>

namespace g2c {

class Canvas2D {
public:
    enum class Blend { Alpha, Add };
    struct Texture;  // backend-defined

    virtual ~Canvas2D() = default;
    // `rgba`: w * h pixels, bytes R, G, B, A (SDL_PIXELFORMAT_ABGR8888 on little-endian), linear filtering.
    virtual Texture* createTexture(int w, int h, const std::uint32_t* rgba, Blend blend) = 0;
    virtual void destroyTexture(Texture* t) = 0;
    // Positions in window pixels; null texture = white. `colorScale` multiplies RGB (SDL's render colour scale).
    virtual void geometry(Texture* t, const SDL_Vertex* v, int nv, const int* idx, int ni, float colorScale = 1.0f) = 0;
};

class SdlRendererCanvas final : public Canvas2D {
public:
    explicit SdlRendererCanvas(SDL_Renderer* r) : mR(r) {}
    Texture* createTexture(int w, int h, const std::uint32_t* rgba, Blend blend) override {
        SDL_Texture* t = SDL_CreateTexture(mR, SDL_PIXELFORMAT_ABGR8888, SDL_TEXTUREACCESS_STATIC, w, h);
        if (t) {
            SDL_UpdateTexture(t, nullptr, rgba, w * 4);
            SDL_SetTextureScaleMode(t, SDL_SCALEMODE_LINEAR);
            SDL_SetTextureBlendMode(t, blend == Blend::Add ? SDL_BLENDMODE_ADD : SDL_BLENDMODE_BLEND);
        }
        return reinterpret_cast<Texture*>(t);
    }
    void destroyTexture(Texture* t) override {
        if (t) SDL_DestroyTexture(reinterpret_cast<SDL_Texture*>(t));
    }
    void geometry(Texture* t, const SDL_Vertex* v, int nv, const int* idx, int ni, float colorScale) override {
        if (colorScale != 1.0f) SDL_SetRenderColorScale(mR, colorScale);
        SDL_RenderGeometry(mR, reinterpret_cast<SDL_Texture*>(t), v, nv, idx, ni);
        if (colorScale != 1.0f) SDL_SetRenderColorScale(mR, 1.0f);
    }

private:
    SDL_Renderer* mR;
};

}  // namespace g2c
