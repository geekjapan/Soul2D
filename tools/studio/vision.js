// Classic worker so the optional MediaPipe WASM loader can use importScripts.
let face, pose, hands
onmessage = async ({data}) => {
    try {
        if (data.init) {
            const mp = await import('/vision/vision_bundle.mjs')
            const files = await mp.FilesetResolver.forVisionTasks('/vision/wasm')
            const options = name=>({runningMode:'VIDEO', baseOptions:{modelAssetPath:'/vision/'+name+'.task'}})
            face = await mp.FaceLandmarker.createFromOptions(files,{
                ...options('face_landmarker'),outputFaceBlendshapes:true,outputFacialTransformationMatrixes:true,
            })
            if (data.body) {
                pose = await mp.PoseLandmarker.createFromOptions(files,options('pose_landmarker_lite'))
                hands = await mp.HandLandmarker.createFromOptions(files,{...options('hand_landmarker'),numHands:2})
            }
            postMessage({ready:true})
            return
        }
        const {image,t} = data
        const f = face.detectForVideo(image,t)
        const p = pose?.detectForVideo(image,t)
        const h = hands?.detectForVideo(image,t)
        postMessage({
            matrix:f.facialTransformationMatrixes[0]?.data,
            blend:Object.fromEntries((f.faceBlendshapes[0]?.categories||[]).map(c=>[c.categoryName,c.score])),
            pose:p?.landmarks[0]?.slice(11,13),
            hands:h?.landmarks.map((points,i)=>({points,side:h.handedness[i][0].categoryName})),
        })
    } catch (e) {
        postMessage({error:String(e)})
    } finally {
        data.image?.close()
    }
}
