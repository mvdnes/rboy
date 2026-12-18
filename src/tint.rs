use glium::{backend::Facade, Program, Surface, VertexBuffer};

/// A 2D vertex as required by Glium.
#[derive(Copy, Clone)]
struct Vertex {
    position: [f32; 2],
}
glium::implement_vertex!(Vertex, position);

/// A triangle that covers the whole screen.
const VERTICES: &[Vertex] = &[
    Vertex {
        position: [-1.0, -1.0],
    },
    Vertex {
        position: [3.0, -1.0],
    },
    Vertex {
        position: [-1.0, 3.0],
    },
];

/// A color value with alpha to represent how the screen will be tinted.
pub struct TintColor {
    /// Red, from 0.0 to 1.0
    pub r: f32,
    /// Green, from 0.0 to 1.0
    pub g: f32,
    /// Blue, from 0.0 to 1.0
    pub b: f32,
    /// Alpha, from 0.0 to 1.0
    pub a: f32,
}

impl TintColor {
    /// Create a new tint with the given field values.
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }
}

/// An object for tinting a Glium Surface.
pub struct Tinter {
    /// A triangle that covers the screen.
    vertices: VertexBuffer<Vertex>,
    /// A simple shader to fill the triangle.
    program: Program,
}

impl Tinter {
    /// Create a new tinter for the given Facade.
    pub fn new<F: Facade>(facade: &F) -> Self {
        // A shader that does nothing but fill a 2D triangle with white.
        // The tinting will be done through the blend settings of the
        // draw parameters.
        let program = glium::Program::from_source(
            facade,
            // vertex
            "#version 140  
            in vec2 position;  
            void main() { gl_Position = vec4(position, 0.0, 1.0); }",
            // fragment
            "#version 140  
            out vec4 color;  
            void main() { color = vec4(1.0); }",
            None,
        )
        .unwrap();
        Self {
            vertices: glium::VertexBuffer::new(facade, VERTICES).unwrap(),
            program,
        }
    }
    pub fn tint<S: Surface>(
        &self,
        surface: &mut S,
        color: TintColor,
    ) -> Result<(), glium::DrawError> {
        // Premultiply the color with the alpha.
        let r = color.r * color.a;
        let g = color.g * color.a;
        let b = color.b * color.a;
        let a = color.a;
        let color = (r, g, b, a);
        // Construct the draw parameters with the blend setting that will
        // apply the tint.
        let params = glium::DrawParameters {
            blend: glium::Blend {
                color: glium::BlendingFunction::Addition {
                    // The source is always 1.0, so multiplying by the constant
                    // create the tint color, which is premultiplied by alpha.
                    source: glium::LinearBlendingFactor::ConstantColor,
                    destination: glium::LinearBlendingFactor::OneMinusConstantAlpha,
                },
                // The alpha channel does not matter.
                alpha: glium::BlendingFunction::AlwaysReplace,
                constant_value: color,
            },
            ..Default::default()
        };
        let indices = glium::index::NoIndices(glium::index::PrimitiveType::TrianglesList);
        let uniforms = glium::uniforms::EmptyUniforms;
        surface.draw(&self.vertices, indices, &self.program, &uniforms, &params)
    }
}
