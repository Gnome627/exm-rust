/* Minimal interface from Rust to the MojoShader SPIR-V profile. */
#define __MOJOSHADER_INTERNAL__ 1
#include "mojoshader_internal.h"

const MOJOSHADER_parseData *exm_dx9_translate(const unsigned char *bytecode, unsigned int length)
{
    return MOJOSHADER_parse("spirv", NULL, bytecode, length, NULL, 0, NULL, 0, NULL, NULL, NULL);
}

const void *exm_dx9_code(const MOJOSHADER_parseData *shader, int *length)
{
    if (shader == NULL || shader->error_count || shader->output_len < (int) sizeof(SpirvPatchTable))
        return NULL;
    *length = shader->output_len - (int) sizeof(SpirvPatchTable);
    return shader->output;
}

int exm_dx9_float_register(const MOJOSHADER_parseData *shader, int slot)
{
    for (int i = 0; i < shader->uniform_count; ++i) {
        const MOJOSHADER_uniform *uniform = &shader->uniforms[i];
        if (uniform->type != MOJOSHADER_UNIFORM_FLOAT || uniform->constant)
            continue;
        const int count = uniform->array_count ? uniform->array_count : 1;
        if (slot < count)
            return uniform->index + slot;
        slot -= count;
    }
    return -1;
}

static void *MOJOSHADERCALL translate_effect_shader(const void *context,
    const char *name, const unsigned char *code, const unsigned int length,
    const MOJOSHADER_swizzle *swizzles, const unsigned int swizzle_count,
    const MOJOSHADER_samplerMap *samplers, const unsigned int sampler_count)
{
    (void) context;
    return (void *) MOJOSHADER_parse("spirv", name, code, length,
        swizzles, swizzle_count, samplers, sampler_count, NULL, NULL, NULL);
}

static void MOJOSHADERCALL delete_effect_shader(const void *context, void *shader)
{
    (void) context;
    MOJOSHADER_freeParseData((const MOJOSHADER_parseData *) shader);
}

static MOJOSHADER_parseData *MOJOSHADERCALL effect_shader_data(void *shader)
{
    return (MOJOSHADER_parseData *) shader;
}

MOJOSHADER_effect *exm_dx9_effect(const unsigned char *code, unsigned int length)
{
    const MOJOSHADER_effectShaderContext callbacks = {
        translate_effect_shader, NULL, delete_effect_shader, effect_shader_data,
        NULL, NULL, NULL, NULL
    };
    return MOJOSHADER_compileEffect(code, length, NULL, 0, NULL, 0, &callbacks);
}

static int annotation(const MOJOSHADER_effectTechnique *technique, const char *name)
{
    for (unsigned int i = 0; i < technique->annotation_count; ++i) {
        const MOJOSHADER_effectAnnotation *a = &technique->annotations[i];
        if (a->name && strcmp(a->name, name) == 0 && a->value_count && a->valuesI)
            return a->valuesI[0] != 0;
    }
    return 0;
}

int exm_dx9_technique(const MOJOSHADER_effect *effect)
{
    int best = -1;
    int rank = -1;
    for (unsigned int i = 0; i < effect->technique_count; ++i) {
        const MOJOSHADER_effectTechnique *t = &effect->techniques[i];
        if (t->pass_count != 1 || annotation(t, "UseAlpha"))
            continue;
        int unsupported = 0;
        for (unsigned int s = 0; s < t->passes[0].state_count; ++s) {
            const MOJOSHADER_effectState *state = &t->passes[0].states[s];
            if ((state->type == MOJOSHADER_RS_ALPHABLENDENABLE || state->type == MOJOSHADER_RS_ALPHATESTENABLE) &&
                state->value.value_count && state->value.valuesI[0])
                unsupported = 1;
        }
        if (unsupported)
            continue;
        const int score = 2 * annotation(t, "Default") + annotation(t, "IsPs20");
        if (score > rank) {
            rank = score;
            best = (int) i;
        }
    }
    return best;
}

const MOJOSHADER_effectShader *exm_dx9_effect_stage(const MOJOSHADER_effect *effect,
    unsigned int technique, unsigned int pass, int pixel)
{
    if (technique >= effect->technique_count || pass >= effect->techniques[technique].pass_count)
        return NULL;
    const MOJOSHADER_effectPass *p = &effect->techniques[technique].passes[pass];
    const MOJOSHADER_renderStateType wanted = pixel ? MOJOSHADER_RS_PIXELSHADER : MOJOSHADER_RS_VERTEXSHADER;
    for (unsigned int i = 0; i < p->state_count; ++i) {
        const MOJOSHADER_effectState *state = &p->states[i];
        if (state->type != wanted || !state->value.value_count)
            continue;
        const unsigned int object = (unsigned int) state->value.valuesI[0];
        if (object < effect->object_count && !effect->objects[object].shader.is_preshader)
            return &effect->objects[object].shader;
    }
    return NULL;
}

const MOJOSHADER_parseData *exm_dx9_stage_code(const MOJOSHADER_effectShader *stage)
{
    return (const MOJOSHADER_parseData *) stage->shader;
}

int exm_dx9_link(const MOJOSHADER_effectShader *vertex, const MOJOSHADER_effectShader *pixel)
{
    const MOJOSHADER_parseData *vs = exm_dx9_stage_code(vertex);
    const MOJOSHADER_parseData *ps = exm_dx9_stage_code(pixel);
    MOJOSHADER_vertexAttribute attrs[16];
    if (!vs || !ps || vs->error_count || ps->error_count || vs->attribute_count > 16)
        return 0;
    for (int i = 0; i < vs->attribute_count; ++i) {
        attrs[i].usage = vs->attributes[i].usage;
        attrs[i].usageIndex = vs->attributes[i].index;
        attrs[i].vertexElementFormat = MOJOSHADER_VERTEXELEMENTFORMAT_VECTOR4;
    }
    return MOJOSHADER_linkSPIRVShaders(vs, ps, attrs, vs->attribute_count);
}

int exm_dx9_attribute(const MOJOSHADER_effectShader *stage, int slot, int *index)
{
    const MOJOSHADER_parseData *shader = exm_dx9_stage_code(stage);
    if (slot >= shader->attribute_count)
        return -1;
    *index = shader->attributes[slot].index;
    return shader->attributes[slot].usage;
}

const char *exm_dx9_uniform(const MOJOSHADER_effect *effect, const MOJOSHADER_effectShader *stage,
    int slot, int *row, float defaults[4])
{
    const MOJOSHADER_parseData *shader = exm_dx9_stage_code(stage);
    const int reg = exm_dx9_float_register(shader, slot);
    if (reg < 0)
        return NULL;
    for (unsigned int i = 0; i < shader->symbol_count && i < stage->param_count; ++i) {
        const MOJOSHADER_symbol *symbol = &shader->symbols[i];
        if (symbol->register_set != MOJOSHADER_SYMREGSET_FLOAT4 ||
            (unsigned int) reg < symbol->register_index ||
            (unsigned int) reg >= symbol->register_index + symbol->register_count ||
            stage->params[i] >= effect->param_count)
            continue;
        const MOJOSHADER_effectValue *value = &effect->params[stage->params[i]].value;
        *row = reg - (int) symbol->register_index;
        if ((unsigned int) (*row * 4 + 4) <= value->value_count && value->valuesF != NULL)
            memcpy(defaults, value->valuesF + *row * 4, sizeof(float) * 4);
        return value->semantic ? value->semantic : "";
    }
    return "";
}

const char *exm_dx9_texture(const MOJOSHADER_effect *effect, const MOJOSHADER_effectShader *stage,
    unsigned int slot, int *clamp)
{
    const char *name = NULL;
    for (unsigned int i = 0; i < stage->sampler_count; ++i) {
        const MOJOSHADER_samplerStateRegister *sampler = &stage->samplers[i];
        if (sampler->sampler_register != slot)
            continue;
        for (unsigned int j = 0; j < sampler->sampler_state_count; ++j) {
            const MOJOSHADER_effectSamplerState *state = &sampler->sampler_states[j];
            if (!state->value.value_count)
                continue;
            if (state->type == MOJOSHADER_SAMP_ADDRESSU)
                *clamp = state->value.valuesTA[0] == MOJOSHADER_TADDRESS_CLAMP;
            if (state->type == MOJOSHADER_SAMP_TEXTURE) {
                const unsigned int object = (unsigned int) state->value.valuesI[0];
                if (object < effect->object_count)
                    name = effect->objects[object].mapping.name;
            }
        }
    }
    if (name != NULL) {
        for (unsigned int i = 0; i < effect->param_count; ++i) {
            const MOJOSHADER_effectValue *value = &effect->params[i].value;
            if (value->semantic && strcmp(value->name, name) == 0)
                return value->semantic;
        }
    }
    return NULL;
}
