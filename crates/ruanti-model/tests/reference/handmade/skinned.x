xof 0303txt 0032
AnimTicksPerSecond { 30; }
Frame Root {
 FrameTransformMatrix { 1,0,0,0,0,1,0,0,0,0,1,0,0,1,0,1;; }
 Frame Arm { FrameTransformMatrix { 0,1,0,0,-1,0,0,0,0,0,1,0,1,0,0,1;; }
  Frame Hand { } }
 Mesh body {
 5; 0;0;0;, 0;2;0;, 3;2;0;, 3;0;1;, 9;9;9;;
 2; 4;0,1,2,3;, 3;0,2,3;;
 MeshNormals { 2; 0;0;-1;, 0;1;0;; 2; 4;0,0,1,1;, 3;0,0,1;; }
 MeshTextureCoords { 5; 0;0;, 0;1;, 1;1;, 1;0;, 0.5;0.5;; }
 MeshMaterialList { 2; 2; 0, 1;
  Material { 1;1;1;1;; 0; 0;0;0;; 0;0;0;; TextureFilename { "a.png"; } }
  { Named } }
 XSkinMeshHeader { 2; 4; 2; }
 SkinWeights { "Arm"; 3; 0, 1, 2; 0.5, 1.0, 0.25; 1,0,0,0,0,1,0,0,0,0,1,0,-1,0,0,1;; }
 SkinWeights { "Ghost"; 2; 0, 3; 0.5, 1.0; 1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1;; }
}

}
Frame { }
AnimationSet Walk {
 Animation { { Arm }
  AnimationKey { 0; 2; 0;4;1,0,0,0;;, 10;4;0.7071,0.7071,0,0;;; }
  AnimationKey { 1; 2; 0;3;1,1,1;;, 20;3;2,1,0.5;;; }
  AnimationKey { 2; 3; 0;3;0,0,0;;, 5;3;0,1,0;;, 20;3;4,1,0;;; }
 }
 Animation Second { AnimationOptions { 1; 0; }
  AnimationKey { 4; 2; 0;16;1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1;;, 8;16;0,0,2,0,0,2,0,0,-2,0,0,0,1,2,3,1;;; }
  { Hand } }
 Animation { AnimationKey { 2; 1; 0;3;1,2,3;;; } }
 Animation { { Later } AnimationKey { 2; 1; 3;3;1,2,3;;; } }
}
