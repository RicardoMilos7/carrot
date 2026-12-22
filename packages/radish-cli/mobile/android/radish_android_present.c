#include "radish_android_present.h"

#include <android/log.h>
#include <string.h>

#define RADISH_LOG_TAG "RadishMobile"

static GLuint compile_shader(GLenum stage, const char *source) {
    GLuint shader = glCreateShader(stage);
    if (!shader) return 0;
    glShaderSource(shader, 1, &source, NULL);
    glCompileShader(shader);
    GLint ok = GL_FALSE;
    glGetShaderiv(shader, GL_COMPILE_STATUS, &ok);
    if (ok) return shader;
    glDeleteShader(shader);
    return 0;
}

static GLuint create_program(void) {
    static const char *vertex =
        "attribute vec4 vertex; varying vec2 uv;"
        "void main() { gl_Position = vec4(vertex.xy, 0.0, 1.0); uv = vertex.zw; }";
    static const char *fragment =
        "precision mediump float; varying vec2 uv; uniform sampler2D frame;"
        "void main() { gl_FragColor = texture2D(frame, uv); }";
    GLuint vs = compile_shader(GL_VERTEX_SHADER, vertex);
    GLuint fs = compile_shader(GL_FRAGMENT_SHADER, fragment);
    GLuint program = 0;
    if (vs && fs) {
        program = glCreateProgram();
        if (program) {
            glAttachShader(program, vs);
            glAttachShader(program, fs);
            glBindAttribLocation(program, 0, "vertex");
            glLinkProgram(program);
            GLint ok = GL_FALSE;
            glGetProgramiv(program, GL_LINK_STATUS, &ok);
            if (!ok) {
                glDeleteProgram(program);
                program = 0;
            }
        }
    }
    if (vs) glDeleteShader(vs);
    if (fs) glDeleteShader(fs);
    return program;
}

static void close_gpu(RadishAndroidPresenter *p) {
    if (p->display != EGL_NO_DISPLAY) {
        if (p->context != EGL_NO_CONTEXT) {
            if (eglGetCurrentContext() == p->context) {
                if (p->texture) glDeleteTextures(1, &p->texture);
                if (p->program) glDeleteProgram(p->program);
                (void)eglMakeCurrent(p->display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
            }
            (void)eglDestroyContext(p->display, p->context);
        }
        if (p->surface != EGL_NO_SURFACE) (void)eglDestroySurface(p->display, p->surface);
        (void)eglTerminate(p->display);
    }
    p->display = EGL_NO_DISPLAY;
    p->surface = EGL_NO_SURFACE;
    p->context = EGL_NO_CONTEXT;
    p->texture = 0;
    p->program = 0;
    p->texture_width = 0;
    p->texture_height = 0;
    p->max_texture = 0;
}

static bool open_gpu(RadishAndroidPresenter *p) {
    static const EGLint wanted[] = {
        EGL_SURFACE_TYPE, EGL_WINDOW_BIT, EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT,
        EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8,
        EGL_DEPTH_SIZE, 0, EGL_STENCIL_SIZE, 0, EGL_NONE,
    };
    static const EGLint settings[] = {EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE};
    EGLConfig config = NULL;
    EGLint count = 0, format = 0;
    p->display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    if (p->display == EGL_NO_DISPLAY || !eglInitialize(p->display, NULL, NULL) ||
        !eglBindAPI(EGL_OPENGL_ES_API) ||
        !eglChooseConfig(p->display, wanted, &config, 1, &count) || count == 0 ||
        !eglGetConfigAttrib(p->display, config, EGL_NATIVE_VISUAL_ID, &format) ||
        ANativeWindow_setBuffersGeometry(p->window, 0, 0, format) != 0) {
        return false;
    }
    p->surface = eglCreateWindowSurface(p->display, config, p->window, NULL);
    if (p->surface == EGL_NO_SURFACE) return false;
    p->context = eglCreateContext(p->display, config, EGL_NO_CONTEXT, settings);
    if (p->context == EGL_NO_CONTEXT ||
        !eglMakeCurrent(p->display, p->surface, p->surface, p->context)) return false;

    p->program = create_program();
    if (!p->program) return false;
    glUseProgram(p->program);
    GLint sampler = glGetUniformLocation(p->program, "frame");
    if (sampler < 0) return false;
    glUniform1i(sampler, 0);
    glGenTextures(1, &p->texture);
    if (!p->texture) return false;
    glActiveTexture(GL_TEXTURE0);
    glBindTexture(GL_TEXTURE_2D, p->texture);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    glGetIntegerv(GL_MAX_TEXTURE_SIZE, &p->max_texture);
    return p->max_texture > 0 && glGetError() == GL_NO_ERROR;
}

static void choose_software(RadishAndroidPresenter *p) {
    close_gpu(p);
    (void)ANativeWindow_setBuffersGeometry(p->window, 0, 0, WINDOW_FORMAT_RGBA_8888);
    p->software = true;
}

void radish_android_presenter_attach(RadishAndroidPresenter *p, ANativeWindow *window,
                                     enum RadishAndroidRenderer renderer) {
    *p = (RadishAndroidPresenter){
        .window = window,
        .display = EGL_NO_DISPLAY,
        .context = EGL_NO_CONTEXT,
        .surface = EGL_NO_SURFACE,
        .renderer = renderer,
    };
    if (renderer == RADISH_ANDROID_SOFTWARE) {
        choose_software(p);
    } else if (!open_gpu(p)) {
        EGLint error = eglGetError();
        close_gpu(p);
        __android_log_print(ANDROID_LOG_WARN, RADISH_LOG_TAG,
                            "OpenGL ES setup failed (EGL 0x%x)%s", error,
                            renderer == RADISH_ANDROID_AUTO ? "; trying software" : "");
        if (renderer == RADISH_ANDROID_AUTO) choose_software(p);
    }
}

void radish_android_presenter_detach(RadishAndroidPresenter *p) {
    close_gpu(p);
    p->window = NULL;
    p->software = false;
}

static enum RadishAndroidPresentation present_software(RadishAndroidPresenter *p,
                                                         const uint8_t *rgba, uint32_t width,
                                                         uint32_t height, uint32_t stride) {
    ANativeWindow_Buffer dst = {0};
    if (ANativeWindow_lock(p->window, &dst, NULL) != 0) return RADISH_ANDROID_PRESENT_RETRY;
    /* The render target can use a lower backing density than the surface.
     * Validate the actual lock dimensions and scale in-place without
     * allocating a second framebuffer. */
    bool valid = dst.bits && dst.width > 0 && dst.height > 0 && dst.stride >= dst.width &&
                 dst.format == WINDOW_FORMAT_RGBA_8888 &&
                 (size_t)dst.stride <= SIZE_MAX / 4u / (uint32_t)dst.height;
    if (valid) {
        uint8_t *out = dst.bits;
        size_t pitch = (size_t)dst.stride * 4u;
        uint32_t cols = (uint32_t)dst.width, rows = (uint32_t)dst.height;
        for (uint32_t row = 0; row < rows; ++row) {
            uint32_t src_row = (uint32_t)((uint64_t)row * height / rows);
            const uint8_t *src = rgba + (size_t)src_row * stride;
            uint8_t *target = out + (size_t)row * pitch;
            if (cols == width) {
                memcpy(target, src, stride);
            } else {
                /* Fixed ratio, without a division per output pixel. */
                uint32_t step = width / cols, extra = width % cols;
                uint32_t x = 0, error = 0;
                for (uint32_t col = 0; col < cols; ++col) {
                    memcpy(target + (size_t)col * 4u, src + (size_t)x * 4u, 4);
                    x += step;
                    error += extra;
                    if (error >= cols) {
                        ++x;
                        error -= cols;
                    }
                }
            }
        }
    }
    int posted = ANativeWindow_unlockAndPost(p->window);
    return valid && posted == 0 ? RADISH_ANDROID_PRESENT_SOFTWARE : RADISH_ANDROID_PRESENT_RETRY;
}

enum RadishAndroidPresentation radish_android_presenter_frame(
    RadishAndroidPresenter *p, const uint8_t *rgba, uint32_t width, uint32_t height,
    uint32_t stride) {
    if (!p->window) return RADISH_ANDROID_PRESENT_RETRY;
    if (!rgba || !width || !height || width > INT32_MAX / 4u || height > INT32_MAX ||
        stride != width * 4u || (size_t)stride > SIZE_MAX / height) {
        return RADISH_ANDROID_PRESENT_FAILED;
    }
    if (!p->software && p->context != EGL_NO_CONTEXT) {
        /* Texture row 0 is the top of the Radish frame. Android's bottom-left
         * viewport convention is accounted for only by these coordinates. */
        static const GLfloat corners[] = {
            -1, -1, 0, 1, 1, -1, 1, 1, -1, 1, 0, 0, 1, 1, 1, 0,
        };
        EGLint viewport_w = 0, viewport_h = 0;
        bool current = eglMakeCurrent(p->display, p->surface, p->surface, p->context);
        if (current &&
            eglQuerySurface(p->display, p->surface, EGL_WIDTH, &viewport_w) &&
            eglQuerySurface(p->display, p->surface, EGL_HEIGHT, &viewport_h) &&
            viewport_w > 0 && viewport_h > 0 &&
            width <= (uint32_t)p->max_texture && height <= (uint32_t)p->max_texture) {
            glViewport(0, 0, viewport_w, viewport_h);
            if (p->texture_width != width || p->texture_height != height) {
                glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, (GLsizei)width, (GLsizei)height, 0,
                             GL_RGBA, GL_UNSIGNED_BYTE, rgba);
                p->texture_width = width;
                p->texture_height = height;
            } else {
                glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, (GLsizei)width, (GLsizei)height,
                                GL_RGBA, GL_UNSIGNED_BYTE, rgba);
            }
            glVertexAttribPointer(0, 4, GL_FLOAT, GL_FALSE, 0, corners);
            glEnableVertexAttribArray(0);
            glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
            if (glGetError() == GL_NO_ERROR && eglSwapBuffers(p->display, p->surface)) {
                return RADISH_ANDROID_PRESENT_GPU;
            }
        }

        __android_log_write(ANDROID_LOG_WARN, RADISH_LOG_TAG,
                            "OpenGL ES presentation failed");
        if (p->renderer != RADISH_ANDROID_AUTO) return RADISH_ANDROID_PRESENT_FAILED;
        choose_software(p);
    }
    if (p->software) return present_software(p, rgba, width, height, stride);
    return RADISH_ANDROID_PRESENT_FAILED;
}
